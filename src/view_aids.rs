//! Things to see while building, none of them written to the map: a walkability
//! overlay, the painted data, a metre grid, a ruler and a scale figure.
use std::collections::HashMap;
use std::path::PathBuf;

use bevy::asset::RenderAssetUsages;
use bevy::light::NotShadowCaster;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use wildstar_formats::area::RawArea;
use wildstar_formats::area::data_write::{NO_CLUTTER, ROAD, ZONE_SLOT};

/// Slopes from this angle on are steep, and from the next one blocked.
pub const WALKABLE: f32 = 30.0;
pub const BLOCKED: f32 = 45.0;
const SIDE: usize = 257;
const TEXELS: usize = 1024;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Measure {
    #[default]
    Off,
    Ruler,
    Figure,
}

#[derive(Default)]
pub struct ViewAids {
    pub slope: bool,
    pub data: bool,
    /// Raised and lowered ground since the last save.
    pub change: bool,
    /// Where the brush masks let brushes act.
    pub masks: bool,
    /// Heights of saved tiles; others are as they were opened.
    pub saved: HashMap<PathBuf, std::sync::Arc<Vec<f32>>>,
    /// Grid spacing in metres, 0 for none.
    pub grid: u32,
    /// Height between contour lines in metres, 0 for none.
    pub contour: u32,
    pub measure: Measure,
    pub ruler: Vec<Vec3>,
    pub figure: Option<Vec3>,
    pub figure_height: f32,
}

impl ViewAids {
    /// Compare with these files from now on.
    pub fn note_saved(&mut self, tiles: &[(PathBuf, Vec<u8>, String)]) {
        for (path, bytes, _) in tiles {
            if let Ok(area) = RawArea::from_bytes(bytes.clone()) {
                self.saved.insert(path.clone(), wildstar_formats::area::tile_heights(&area).heights.into());
            }
        }
    }

    pub fn click(&mut self, hit: Vec3) {
        match self.measure {
            Measure::Ruler => {
                if self.ruler.len() >= 2 { self.ruler.clear(); }
                self.ruler.push(hit);
            }
            Measure::Figure => self.figure = Some(hit),
            Measure::Off => {}
        }
    }

    pub fn ruler_text(&self) -> Option<String> {
        let &[a, b] = self.ruler.as_slice() else { return None };
        let flat = Vec2::new(b.x - a.x, b.z - a.z).length();
        let rise = b.y - a.y;
        Some(format!("{:.1} m across, {:+.1} m up, {:.1} m straight, {:.0}°",
            flat, rise, a.distance(b), rise.abs().atan2(flat).to_degrees()))
    }
}

/// Slope in degrees of the 2 m quad with its low corner at `(x, z)`.
pub fn slope_degrees(heights: &[f32], x: usize, z: usize) -> f32 {
    let h = |x: usize, z: usize| heights[z * SIDE + x];
    let dx = (h(x + 1, z) + h(x + 1, z + 1) - h(x, z) - h(x, z + 1)) / 4.0;
    let dz = (h(x, z + 1) + h(x + 1, z + 1) - h(x, z) - h(x + 1, z)) / 4.0;
    (dx * dx + dz * dz).sqrt().atan().to_degrees()
}

/// Orange for raised, blue for lowered ground; 10 m and more is strongest.
fn change_colour(rise: f32) -> [u8; 4] {
    // Less than half a height unit is rounding.
    if rise.abs() < 0.0625 { return [0; 4]; }
    let alpha = 50.0 + 160.0 * (rise.abs() / 10.0).min(1.0).sqrt();
    let [r, g, b] = if rise > 0.0 { [255, 120, 0] } else { [0, 90, 255] };
    [r, g, b, alpha as u8]
}

/// Value of a 257x257 grid at an overlay texel.
fn between(grid: &[f32], x: usize, z: usize) -> f32 {
    let (cx, cz) = ((x / 4).min(SIDE - 2), (z / 4).min(SIDE - 2));
    let (u, v) = (x as f32 / 4.0 - cx as f32, z as f32 / 4.0 - cz as f32);
    let h = |x: usize, z: usize| grid[z * SIDE + x];
    let top = h(cx, cz) * (1.0 - u) + h(cx + 1, cz) * u;
    let bottom = h(cx, cz + 1) * (1.0 - u) + h(cx + 1, cz + 1) * u;
    top * (1.0 - v) + bottom * v
}

/// RGBA of the overlay, 0.5 m per texel. `rise` is the change since the last
/// save, `reach` what the brush masks allow.
fn paint_texture(zone: Option<u32>, aids: (bool, bool, u32, u32), heights: &[f32], area: &RawArea,
    masks: &crate::shaping::Masks, centre: Vec2, rise: Option<&[f32]>, reach: Option<&[f32]>) -> Vec<u8> {
    let (slope, data, grid, contour) = aids;
    // Which band between two contour lines a texel lies in.
    let band = |x: usize, z: usize| (between(heights, x, z) / contour as f32).floor() as i32;
    let mut out = vec![0u8; TEXELS * TEXELS * 4];
    for z in 0..TEXELS {
        for x in 0..TEXELS {
            let mut colour = [0u8; 4];
            if slope {
                let angle = slope_degrees(heights, x / 4, z / 4);
                colour = if angle < WALKABLE { [40, 220, 60, 70] }
                    else if angle <= BLOCKED { [255, 210, 20, 140] }
                    else { [255, 30, 20, 160] };
            }
            if let Some(rise) = rise {
                let changed = change_colour(between(rise, x, z));
                if changed[3] > 0 { colour = changed; }
            }
            if let Some(reach) = reach {
                let share = between(reach, x, z);
                if share > 0.02 { colour = [30, 230, 90, (150.0 * share) as u8]; }
            }
            if data && let Some(cell) = area.cells[z / 64 * 16 + x / 64].as_ref() {
                let flags = cell.zone_flag(x % 64, z % 64).unwrap_or(0);
                if let Some(id) = cell.zones().map(|ids| ids[usize::from((flags & ZONE_SLOT) >> 3)])
                    && id != 0 {
                    let h = id.wrapping_mul(2_654_435_761);
                    colour = [(h >> 24) as u8 | 40, (h >> 16) as u8 | 40, (h >> 8) as u8 | 40, 70];
                }
                if zone.is_none() {
                    if flags & ROAD != 0 { colour = [255, 140, 0, 150]; }
                    if flags & NO_CLUTTER != 0 { colour = [220, 40, 220, 140]; }
                } else if cell.zones().map(|ids| ids[usize::from((flags & ZONE_SLOT) >> 3)]) == zone
                    && zone != Some(0) {
                    colour = [20, 220, 180, 155];
                }
                // Holes are per vertex, drawn around it.
                if cell.hole_vertex(((x % 64) + 2) / 4, ((z % 64) + 2) / 4) { colour = [0, 0, 0, 190]; }
            }
            if grid > 0 {
                let step = grid as usize * 2;
                let cell_line = x % 64 == 0 || z % 64 == 0;
                if cell_line { colour = [255, 255, 255, 170]; }
                else if x % step == 0 || z % step == 0 { colour = [255, 255, 255, 90]; }
            }
            if contour > 0 {
                let here = band(x, z);
                if (x + 1 < TEXELS && band(x + 1, z) != here) || (z + 1 < TEXELS && band(x, z + 1) != here) {
                    colour = [30, 20, 10, 190];
                }
            }
            let world = centre - Vec2::splat(256.0) + Vec2::new(x as f32, z as f32) * 0.5;
            if masks.is_protected(world) { colour = [240, 40, 40, 120]; }
            out[(z * TEXELS + x) * 4..][..4].copy_from_slice(&colour);
        }
    }
    out
}

fn overlay_mesh(heights: &[f32], present: &[bool], centre: Vec2) -> Mesh {
    let mut positions = Vec::with_capacity(SIDE * SIDE);
    let mut uvs = Vec::with_capacity(SIDE * SIDE);
    for z in 0..SIDE {
        for x in 0..SIDE {
            positions.push([centre.x - 256.0 + x as f32 * 2.0, heights[z * SIDE + x] + 0.15,
                centre.y - 256.0 + z as f32 * 2.0]);
            uvs.push([x as f32 / 256.0, z as f32 / 256.0]);
        }
    }
    let mut indices = Vec::with_capacity(256 * 256 * 6);
    for z in 0..256 {
        for x in 0..256 {
            let a = z * SIDE + x;
            let corners = [a, a + SIDE, a + 1, a + SIDE + 1];
            if corners.iter().any(|&i| !present[i]) { continue; }
            let [a, c, b, d] = corners.map(|i| i as u32);
            indices.extend([a, c, b, b, c, d]);
        }
    }
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 1.0, 0.0]; positions.len()])
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
        .with_inserted_indices(Indices::U32(indices))
}

struct Shown {
    signature: (bool, bool, u32, u32, u64, u64, u64, u64, Option<u32>, u64),
    entity: Entity,
}

#[derive(Resource, Default)]
pub struct Overlays(HashMap<PathBuf, Shown>);

/// Keep one overlay per tile near the camera up to date.
#[allow(clippy::too_many_arguments)]
pub fn update_overlays(
    mut commands: Commands,
    state: Res<crate::ParaWorldState>,
    loaded: Res<crate::LoadedArea>,
    edit: Res<crate::terrain_edit::TerrainEdit>,
    streaming: Res<crate::streaming::WorldStreaming>,
    orbit: Res<crate::OrbitCamera>,
    mut shown: ResMut<Overlays>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let aids = &state.aids;
    let mut wanted: Vec<(PathBuf, Vec2, &RawArea, Option<wildstar_formats::area::HeightGrid>, u64)> = Vec::new();
    let masks = &edit.options.masks;
    let shown_masks = !masks.protected.is_empty();
    let zone = state.zone_sky.overlay_zone();
    let data = if state.zone_sky.painting() { zone.is_some() } else { aids.data };
    if aids.slope || aids.change || aids.masks || data || aids.grid > 0 || aids.contour > 0 || shown_masks {
        if streaming.active_map.is_some() {
            let focus = Vec2::new(orbit.focus.x, orbit.focus.z);
            for (coords, tile) in &streaming.loaded_tiles {
                let c = coords.world_center();
                let centre = Vec2::new(c[0], c[2]);
                if (centre - focus).abs().max_element() > 600.0 { continue; }
                let bound = streaming.bound_tile == Some(*coords) && edit.is_ready();
                let revision = if bound { edit.revision | 1 << 63 } else { streaming.cross.serial };
                wanted.push((tile.path.clone(), centre, &tile.raw_area, None, revision));
                if bound {
                    wanted.last_mut().unwrap().3 = edit.grid();
                }
            }
        } else if let (Some(area), Some(path)) = (loaded.tile.as_ref(), edit.source.clone()) {
            wanted.push((path, edit.origin, area, edit.grid(), edit.revision));
        }
    }
    shown.0.retain(|path, old| {
        let keep = wanted.iter().any(|w| &w.0 == path);
        if !keep { commands.entity(old.entity).despawn(); }
        keep
    });
    // Rebuilding waits for the stroke to end; one tile per frame.
    if edit.stroking() || state.data.stroking() { return; }
    for (path, centre, area, live, revision) in wanted {
        let saved = aids.saved.get(&path).filter(|_| aids.change);
        // What the two colourings depend on besides the ground.
        let extra = if aids.masks { masks.signature() } else { 0 }
            ^ if aids.change { saved.map_or(1, |s| s.as_ptr() as u64) } else { 0 };
        let signature = (aids.slope, data, aids.grid, aids.contour, revision, state.data.serial,
            std::ptr::from_ref(area) as u64, masks.serial, zone, extra);
        if shown.0.get(&path).is_some_and(|s| s.signature == signature) { continue; }
        let stored = streaming.loaded_tiles.values().find(|t| t.path == path)
            .and_then(|t| t.cached_heights.as_ref());
        let Some(grid) = live.as_ref().or(stored) else { continue };
        let rise = aids.change.then(|| {
            let opened;
            let old = match saved {
                Some(saved) => saved.as_slice(),
                None => { opened = wildstar_formats::area::tile_heights(area); opened.heights.as_slice() }
            };
            grid.heights.iter().zip(old).map(|(now, old)| now - old).collect::<Vec<f32>>()
        });
        let reach = if aids.masks { masks.grid(&grid.heights, centre) } else { None }.map(|mut reach| {
            let corner = crate::area_ops::key(centre - Vec2::splat(256.0));
            let margin = masks.curve_margin();
            let mut ground = crate::patch::Patch::new((corner.0 - margin, corner.1 - margin),
                SIDE + 2 * margin as usize);
            streaming.read_patch(&mut ground, &edit);
            masks.with_curve(&mut reach, centre, &ground);
            reach
        });
        let pixels = paint_texture(zone, (aids.slope, data, aids.grid, aids.contour), &grid.heights, area, masks, centre,
            rise.as_deref(), reach.as_deref());
        let image = images.add(Image::new(
            Extent3d { width: TEXELS as u32, height: TEXELS as u32, depth_or_array_layers: 1 },
            TextureDimension::D2, pixels, TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::RENDER_WORLD));
        let material = materials.add(StandardMaterial {
            base_color_texture: Some(image),
            unlit: true,
            alpha_mode: AlphaMode::Blend,
            depth_bias: 200.0,
            cull_mode: None,
            ..default()
        });
        let entity = commands.spawn((
            Mesh3d(meshes.add(overlay_mesh(&grid.heights, &grid.present, centre))),
            MeshMaterial3d(material),
            Transform::default(),
            NotShadowCaster,
        )).id();
        if let Some(old) = shown.0.insert(path, Shown { signature, entity }) {
            commands.entity(old.entity).despawn();
        }
        break;
    }
}

/// The ruler and the scale figure as lines.
pub fn draw_measures(state: Res<crate::ParaWorldState>, mut gizmos: Gizmos) {
    let aids = &state.aids;
    let yellow = Color::srgb(1.0, 0.9, 0.2);
    let up = Vec3::Y * 0.4;
    for &p in &aids.ruler {
        gizmos.line(p, p + Vec3::Y * 2.0, yellow);
    }
    if let &[a, b] = aids.ruler.as_slice() {
        gizmos.line(a + up, b + up, yellow);
        // A tick every five metres.
        let length = a.distance(b);
        for i in 1..(length / 5.0) as usize {
            let p = a.lerp(b, i as f32 * 5.0 / length) + up;
            gizmos.line(p, p + Vec3::Y * 0.8, yellow);
        }
    }
    let Some(foot) = aids.figure else { return };
    let h = aids.figure_height.max(0.5);
    let at = |x: f32, y: f32| foot + Vec3::new(x * h, y * h, 0.0);
    let cyan = Color::srgb(0.2, 0.95, 1.0);
    for turn in [Quat::IDENTITY, Quat::from_rotation_y(std::f32::consts::FRAC_PI_2)] {
        let line = |gizmos: &mut Gizmos, a: Vec3, b: Vec3| {
            gizmos.line(foot + turn * (a - foot), foot + turn * (b - foot), cyan);
        };
        line(&mut gizmos, at(-0.12, 0.0), at(0.0, 0.47));
        line(&mut gizmos, at(0.12, 0.0), at(0.0, 0.47));
        line(&mut gizmos, at(0.0, 0.47), at(0.0, 0.82));
        line(&mut gizmos, at(-0.2, 0.55), at(0.0, 0.78));
        line(&mut gizmos, at(0.2, 0.55), at(0.0, 0.78));
        line(&mut gizmos, at(-0.08, 0.91), at(0.0, 1.0));
        line(&mut gizmos, at(0.08, 0.91), at(0.0, 1.0));
        line(&mut gizmos, at(-0.08, 0.91), at(0.0, 0.82));
        line(&mut gizmos, at(0.08, 0.91), at(0.0, 0.82));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_show_their_direction() {
        assert_eq!(change_colour(0.0)[3], 0);
        let (up, more, down) = (change_colour(1.0), change_colour(8.0), change_colour(-1.0));
        assert!(up[0] > up[2] && down[2] > down[0] && more[3] > up[3]);
    }

    #[test]
    fn slopes_and_the_ruler_measure_in_metres() {
        // Rising 2 m per 2 m is 45 degrees.
        let heights: Vec<f32> = (0..SIDE * SIDE).map(|i| (i % SIDE) as f32 * 2.0).collect();
        assert!((slope_degrees(&heights, 3, 3) - 45.0).abs() < 0.01);
        let mut aids = ViewAids { measure: Measure::Ruler, ..Default::default() };
        aids.click(Vec3::ZERO);
        aids.click(Vec3::new(3.0, 4.0, 0.0));
        assert!(aids.ruler_text().unwrap().starts_with("3.0 m across, +4.0 m up, 5.0 m straight"));
    }
}
