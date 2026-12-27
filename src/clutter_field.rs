//! Ground clutter around the camera, built like the client's worker:
//! per 32 m cell `min(8000, density * 16)` trials, layer picked by squared blend
//! weights, merged into one static mesh per texture with the client's buffer limits.
//! The random sequence differs from the client's.
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use bevy::asset::{embedded_asset, RenderAssetUsages};
use bevy::light::NotShadowCaster;
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, ShaderType};
use bevy::shader::ShaderRef;
use wildstar_formats::area::{AreaCell, HeightGrid, RawArea};

use crate::client_data::ClientFiles;
use crate::clutter::{next, sample_height};
use crate::clutter_native::{blended_weights, Catalog};
use crate::terrain_splat::SPLAT_CELL_SAMPLES;
use crate::{ParaWorldState, LoadedArea, OrbitCamera};

const CELL: f32 = 32.0;
/// Plants of own maps have more detail than the game's; they get this many times the limit.
const OWN_ROOM: usize = 12;
/// Vertex and index limit of one cell's buffers in the client.
const MAX_VERTICES: usize = 0x4000;
const MAX_INDICES: usize = 0x10000;
const CELLS_PER_FRAME: usize = 3;

pub type ClutterFieldMaterial = ExtendedMaterial<StandardMaterial, ClutterFieldExt>;

#[derive(Clone, Copy, Debug, Default, PartialEq, ShaderType, Reflect)]
pub struct ClutterFieldParams {
    pub sh: [Vec4; 9],
    pub lighting: Vec4,
    /// x: strength of the additive layer tint.
    pub tint: Vec4,
}

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct ClutterFieldExt {
    #[uniform(100)]
    pub params: ClutterFieldParams,
    #[texture(101, filterable = false)]
    pub ramps: Option<Handle<Image>>,
}

impl MaterialExtension for ClutterFieldExt {
    fn fragment_shader() -> ShaderRef {
        "embedded://ParaWorldEditor/clutter_field.wesl".into()
    }
}

pub struct ClutterFieldPlugin;
impl Plugin for ClutterFieldPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "clutter_field.wesl");
        app.add_plugins(MaterialPlugin::<ClutterFieldMaterial>::default())
            .init_resource::<ClutterField>()
            .add_systems(Update, (update_field, sync_lighting));
    }
}

/// CPU copy of one model part.
struct Part {
    texture: Option<Handle<Image>>,
    cutout: bool,
    positions: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    /// Linear vertex colour times the material's base colour.
    colors: Vec<[f32; 3]>,
    indices: Vec<u32>,
}

#[derive(Default)]
struct Merged {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    uvs: Vec<[f32; 2]>,
    /// Packed additive tint, see `pack_tint`.
    tints: Vec<[f32; 2]>,
    colors: Vec<[f32; 4]>,
    indices: Vec<u32>,
    cutout: bool,
}

#[derive(Resource, Default)]
pub struct ClutterField {
    catalog_root: String,
    catalog_generation: u64,
    catalog: Option<Arc<Catalog>>,
    /// World cell to its entities; empty cells are remembered too.
    cells: HashMap<IVec2, Vec<Entity>>,
    models: HashMap<String, Option<Arc<Vec<Part>>>>,
    materials: HashMap<(Option<AssetId<Image>>, bool), Handle<ClutterFieldMaterial>>,
    /// Average colour (gamma space) of a WorldLayer's colour map.
    layer_colors: HashMap<u32, Vec3>,
    /// The tile being edited, with its unsaved weights and clutter masks.
    edited: Option<(IVec2, Arc<RawArea>, Arc<HeightGrid>)>,
    /// Painted weights of the edited tile; the AREA copy still has the old ones.
    edited_paint: Option<Vec<u8>>,
    /// Its painted ground colour, which the AREA copy does not have yet either.
    edited_tint: Option<Vec<u8>>,
    edited_revision: (u64, u64, u64),
    /// Frames since the edited tile changed.
    waited: u8,
    edited_source: Option<std::path::PathBuf>,
    /// Last write-back of neighbouring tiles that the plants have seen.
    seen_neighbours: u64,
    pub instances: HashMap<IVec2, usize>,
}

impl ClutterField {
    fn clear(&mut self, commands: &mut Commands) {
        for (_, entities) in self.cells.drain() {
            for entity in entities {
                commands.entity(entity).despawn();
            }
        }
        self.instances.clear();
    }

    fn drop_cell(&mut self, commands: &mut Commands, cell: IVec2) {
        for entity in self.cells.remove(&cell).unwrap_or_default() {
            commands.entity(entity).despawn();
        }
        self.instances.remove(&cell);
    }
}

/// World cell of the first cell of a tile centred at `origin`.
fn first_cell(origin: Vec2) -> IVec2 {
    ((origin - Vec2::splat(256.0)) / CELL).round().as_ivec2()
}

/// The additive tint (0..2 per channel) as two floats that stay exact across
/// interpolation: `r * 256 + g` and `b`, each channel 8 bit.
fn pack_tint(add: Vec3) -> [f32; 2] {
    let q = |v: f32| (v / 2.0).clamp(0.0, 1.0).mul_add(255.0, 0.5).floor();
    [q(add.x) * 256.0 + q(add.y), q(add.z)]
}

fn gamma(linear: f32) -> f32 {
    linear.max(0.0).powf(1.0 / 2.2)
}

#[allow(clippy::too_many_arguments)]
pub fn update_field(
    mut commands: Commands,
    state: Res<ParaWorldState>,
    loaded: Res<LoadedArea>,
    edit: Res<crate::terrain_edit::TerrainEdit>,
    paint: Res<crate::terrain_paint::TerrainPaint>,
    clutter_paint: Res<crate::clutter_paint::ClutterPaint>,
    streaming: Res<crate::streaming::WorldStreaming>,
    client: Res<ClientFiles>,
    orbit: Res<OrbitCamera>,
    mut field: ResMut<ClutterField>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut layered: ResMut<Assets<crate::m3_layers::M3LayerMaterial>>,
    mut field_materials: ResMut<Assets<ClutterFieldMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    let enabled = state.clutter_preview_enabled && state.clutter_native_mode;
    let Some(index) = client.index.as_deref().filter(|_| enabled) else {
        field.clear(&mut commands);
        return;
    };
    let log_counts = std::env::var_os("PARAWORLD_CLUTTER_LOG").is_some();
    let generation = crate::clutter_native::generation();
    if field.catalog_root != client.root_text || field.catalog_generation != generation {
        field.clear(&mut commands);
        field.catalog_generation = generation;
        field.catalog_root = client.root_text.clone();
        field.catalog = crate::clutter_native::load_catalog(index).ok().map(Arc::new);
        field.models.clear();
        field.materials.clear();
        field.layer_colors.clear();
        field.edited_source = None;
    }
    let Some(catalog) = field.catalog.clone() else { return };

    // Snapshot the edited tile whenever a finished stroke changed it.
    let revision = (edit.revision, paint.revision, clutter_paint.revision);
    let stroking = edit.stroking() || paint.stroking() || clutter_paint.stroking();
    let stale = field.edited_source != edit.source || field.edited_revision != revision;
    field.waited = if stale && !stroking { field.waited + 1 } else { 0 };
    // A few frames later: the end of a stroke and a change of tile have enough to do.
    if field.waited > 3 {
        field.waited = 0;
        let old = (field.edited.take(), field.edited_paint.take(), field.edited_tint.take());
        field.edited = loaded.tile.as_ref().zip(edit.grid()).map(|(source, grid)| {
            let mut area = if paint.ready() { paint.preview_area(source) } else { source.clone() };
            clutter_paint.apply_preview(&mut area);
            (first_cell(edit.origin), Arc::new(area), Arc::new(grid))
        });
        field.edited_paint = paint.ready().then(|| paint.render_weight_overlay()).flatten();
        field.edited_tint = loaded.tile.as_ref().filter(|_| paint.colors_ready()).map(|source| {
            let mut tint = Vec::new();
            paint.upload_splat_tint(source, 0, &mut tint);
            tint
        });
        // The same tile changed: rebuild the cells it changed in. Switching tiles keeps them.
        if field.edited_source == edit.source
            && let ((Some((first, area, grid)), painted, tint), Some((_, new_area, new_grid))) = (&old, field.edited.clone()) {
            for cell in changed_cells((area, grid, painted.as_deref(), tint.as_deref()),
                (&new_area, &new_grid, field.edited_paint.as_deref(), field.edited_tint.as_deref())) {
                field.drop_cell(&mut commands, *first + IVec2::new((cell % 16) as i32, (cell / 16) as i32));
            }
        }
        field.edited_source = edit.source.clone();
        field.edited_revision = revision;
    }

    // Neighbours changed by a brush that reached over the border.
    if field.seen_neighbours != streaming.cross.serial {
        field.seen_neighbours = streaming.cross.serial;
        for coords in &streaming.cross.written {
            let centre = coords.world_center();
            let first = first_cell(Vec2::new(centre[0], centre[2]));
            let painted = streaming.cross.cells.1.get(coords)
                .filter(|_| streaming.cross.cells.0 == streaming.cross.serial).cloned();
            for cell in painted.unwrap_or_else(|| (0..256).collect()) {
                field.drop_cell(&mut commands, first + IVec2::new((cell % 16) as i32, (cell / 16) as i32));
            }
        }
    }

    let eye = orbit.origin();
    let radius = state.clutter_view_distance.max(CELL);
    let distance = |cell: IVec2| {
        ((cell.as_vec2() + Vec2::splat(0.5)) * CELL).distance(Vec2::new(eye.x, eye.z))
    };
    let far: Vec<IVec2> = field.cells.keys().copied()
        .filter(|&cell| distance(cell) > radius + CELL).collect();
    for cell in far {
        field.drop_cell(&mut commands, cell);
    }

    // Loaded tiles by their first cell; the edited one wins over its streamed copy.
    let edited_paint = field.edited_paint.take();
    let edited_tint = field.edited_tint.take();
    let mut painted: BTreeMap<(i32, i32), &[u8]> = BTreeMap::new();
    let mut tints: BTreeMap<(i32, i32), &[u8]> = BTreeMap::new();
    let mut tiles: BTreeMap<(i32, i32), (&RawArea, &HeightGrid)> = BTreeMap::new();
    for (coords, tile) in &streaming.loaded_tiles {
        if let Some(grid) = tile.cached_heights.as_ref() {
            let centre = coords.world_center();
            let first = first_cell(Vec2::new(centre[0], centre[2]));
            tiles.insert((first.x, first.y), (&tile.raw_area, grid));
            if let Some(overlay) = tile.splat_weight_overlay.as_deref() {
                painted.insert((first.x, first.y), overlay);
            }
            if let Some(tint) = tile.splat_tint.as_deref() {
                tints.insert((first.x, first.y), tint);
            }
        }
    }
    let edited = field.edited.clone();
    if let Some((first, area, grid)) = edited.as_ref() {
        tiles.insert((first.x, first.y), (area, grid));
        if let Some(overlay) = edited_paint.as_deref() {
            painted.insert((first.x, first.y), overlay);
        }
        if let Some(tint) = edited_tint.as_deref() {
            tints.insert((first.x, first.y), tint);
        }
    }

    let mut wanted = Vec::new();
    let reach = (radius / CELL).ceil() as i32;
    let centre = (Vec2::new(eye.x, eye.z) / CELL).floor().as_ivec2();
    for z in -reach..=reach {
        for x in -reach..=reach {
            let cell = centre + IVec2::new(x, z);
            if distance(cell) <= radius && !field.cells.contains_key(&cell) {
                wanted.push(cell);
            }
        }
    }
    wanted.sort_by(|a, b| distance(*a).total_cmp(&distance(*b)));

    let mut model_budget = 4usize;
    let mut built = 0;
    for cell in wanted {
        if built >= CELLS_PER_FRAME {
            break;
        }
        let Some((first, &(area, grid))) = tiles.iter()
            .map(|(&(x, z), tile)| (IVec2::new(x, z), tile))
            .find(|(first, _)| (cell - *first).cmpge(IVec2::ZERO).all()
                && (cell - *first).cmplt(IVec2::splat(16)).all())
        else {
            continue;
        };
        let local = cell - first;
        let cell_index = (local.y * 16 + local.x) as usize;
        let Some(source) = area.cells[cell_index].as_ref() else {
            field.cells.insert(cell, Vec::new());
            continue;
        };
        let Some(ids) = source.layers() else {
            field.cells.insert(cell, Vec::new());
            continue;
        };
        let max_density = ids.iter()
            .filter_map(|id| catalog.layers.get(id))
            .flat_map(|layer| layer.clutter_ids)
            .filter_map(|id| catalog.presets.get(&id))
            .map(|preset| preset.density)
            .fold(0.0f32, f32::max);
        let trials = ((max_density * 16.0).round() as usize).min(8000);
        if trials == 0 {
            field.cells.insert(cell, Vec::new());
            continue;
        }
        let mut average = [None::<Vec3>; 4];
        for (slot, id) in ids.iter().enumerate() {
            let Some(layer) = catalog.layers.get(id) else { continue };
            let colour = *field.layer_colors.entry(*id).or_insert_with(|| {
                average_colour(index, &layer.color_map).unwrap_or(Vec3::splat(0.5))
            });
            average[slot] = Some(colour);
        }

        // A slot without a layer barely counts, so the others take its share.
        let height_scales: [f32; 4] = std::array::from_fn(|k| match catalog.layers.get(&ids[k]) {
            Some(layer) => layer.height_blend.map_or(1.0, |h| h.scale),
            None => 0.001,
        });

        let mut rng = (cell.x as u32).wrapping_mul(0x9E37_79B1)
            ^ (cell.y as u32).wrapping_mul(0x85EB_CA77) ^ 0xA341_316C;
        rng = rng.max(1);
        let tile_origin = (first.as_vec2() * CELL) + Vec2::splat(256.0);
        let mut merged: HashMap<(Option<AssetId<Image>>, bool), (Option<Handle<Image>>, Merged)> =
            HashMap::new();
        let (mut vertex_total, mut index_total, mut placed) = (0usize, 0usize, 0usize);
        let mut by_model: std::collections::BTreeMap<String, usize> = Default::default();
        let mut waiting = false;
        for _ in 0..trials {
            let x = next(&mut rng) * CELL;
            let z = next(&mut rng) * CELL;
            let rolls: [f32; 5] = std::array::from_fn(|_| next(&mut rng));
            let px = (x * 2.0).floor().min(63.0) as usize;
            let pz = (z * 2.0).floor().min(63.0) as usize;
            if source.zone_flag(px, pz).is_some_and(|flags| flags & 0x20 != 0) {
                continue;
            }
            // The client's sampler reports the hole bit of the height sample (1/16 of the cell).
            if source.hole_vertex((x * 0.5) as usize, (z * 0.5) as usize) {
                continue;
            }
            let paint = painted.get(&(first.x, first.y)).copied();
            let weights = layer_weights(source, cell_index, x * 2.0, z * 2.0, height_scales, paint);
            let mut roll = rolls[0];
            let Some(slot) = weights.iter().position(|&w| {
                roll -= w;
                roll <= 0.0
            }) else {
                continue;
            };
            if weights[slot] < 0.25 {
                continue;
            }
            let selector = source.clutter_selector(px, pz, slot).unwrap_or(0) as usize;
            let Some(preset) = catalog.layers.get(&ids[slot])
                .and_then(|layer| catalog.presets.get(&layer.clutter_ids[selector]))
            else {
                continue;
            };
            if rolls[1] * max_density > preset.density {
                continue;
            }
            let total: f32 = preset.assets.iter()
                .filter(|a| !a.path.is_empty()).map(|a| a.weight.max(0.0)).sum();
            let mut roll = rolls[2] * total;
            let Some(asset) = preset.assets.iter()
                .filter(|a| !a.path.is_empty() && a.weight > 0.0)
                .find(|a| {
                    roll -= a.weight;
                    roll <= 0.0
                })
            else {
                continue;
            };
            let vx = local.x as f32 * 16.0 + x * 0.5;
            let vz = local.y as f32 * 16.0 + z * 0.5;
            let Some((height, _)) = sample_height(grid, vx, vz) else { continue };

            let path = asset.path.replace('\\', "/");
            let parts = match field.models.get(&path) {
                Some(parts) => parts.clone(),
                None => {
                    if model_budget == 0 {
                        waiting = true;
                        break;
                    }
                    let mut budget = 1;
                    model_budget -= 1;
                    let model = client.prop_models.load(index, &mut meshes, &mut materials,
                        &mut layered, &mut images, &path, &mut budget);
                    let parts = model.map(|model| {
                        Arc::new(model.parts.iter().filter_map(|part| {
                            copy_part(meshes.get(&part.mesh)?, materials.get(&part.material)?)
                        }).collect::<Vec<_>>())
                    });
                    if parts.is_none() {
                        bevy::log::warn!("clutter model not loaded: {path}");
                    }
                    if log_counts && let Some(parts) = &parts {
                        let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
                        for p in parts.iter().flat_map(|p| p.positions.iter()) {
                            lo = lo.min(Vec3::from_array(*p));
                            hi = hi.max(Vec3::from_array(*p));
                        }
                        bevy::log::info!("clutter model {path}: size {:?} (x, y up, z) m, parts {:?}", hi - lo,
                            parts.iter().map(|p| (p.texture.is_some(), p.cutout, p.colors.first().copied())).collect::<Vec<_>>());
                    }
                    field.models.insert(path, parts.clone());
                    parts
                }
            };
            let Some(parts) = parts else { continue };
            let vertices: usize = parts.iter().map(|p| p.positions.len()).sum();
            let indices: usize = parts.iter().map(|p| p.indices.len()).sum();
            let h = |x: f32, z: f32| {
                sample_height(grid, x.clamp(0.0, 256.0), z.clamp(0.0, 256.0))
                    .map_or(height, |s| s.0)
            };
            // One grid step of the height samples is 2 m.
            let ground_normal = Vec3::new(h(vx - 0.5, vz) - h(vx + 0.5, vz), 2.0,
                h(vx, vz - 0.5) - h(vx, vz + 0.5)).normalize();
            if preset.max_slope > 0.0 && ground_normal.y < preset.max_slope.to_radians().cos() {
                continue;
            }
            let room = if crate::godot_project::is_scene(&asset.path) { OWN_ROOM } else { 1 };
            if vertex_total + vertices > MAX_VERTICES * room || index_total + indices > MAX_INDICES * room {
                break;
            }
            vertex_total += vertices;
            index_total += indices;
            placed += 1;
            if log_counts {
                let key = format!("layer {} slot {slot} sel {selector} clutter {} {}", ids[slot],
                    catalog.layers[&ids[slot]].clutter_ids[selector], asset.path);
                *by_model.entry(key).or_default() += 1;
            }

            let scale = asset.min_scale + rolls[3] * (asset.max_scale - asset.min_scale);
            let yaw = asset.rotation_min + rolls[4] * (asset.rotation_max - asset.rotation_min);
            let mut rotation = Quat::from_rotation_y(yaw);
            if asset.flags & 2 != 0 {
                rotation = Quat::from_rotation_arc(Vec3::Y, ground_normal) * rotation;
            }
            // Ground colour: the terrain tint, and for flag 4 the blend of the
            // layer colours relative to the layer the plant grows on.
            let mut ground = tints.get(&(first.x, first.y))
                .and_then(|tint| tint_at(tint, cell_index, px, pz))
                .unwrap_or_else(|| Vec3::from_array(crate::terrain_material::macro_tint(source, px, pz)));
            if std::env::var_os("PARAWORLD_CLUTTER_NOGROUND").is_some() { ground = Vec3::ONE; }
            let mut excess = Vec3::ZERO;
            if asset.flags & 4 != 0 && let Some(own) = average[slot] {
                // The layers the ground is made of, with the share nothing covers at 0.5.
                let covered: f32 = weights.iter().sum::<f32>().min(1.0);
                let blended: Vec3 = (0..4)
                    .map(|k| average[k].unwrap_or(own) * weights[k]).sum::<Vec3>()
                    + Vec3::splat(0.5 * (1.0 - covered));
                ground *= (blended / own.max(Vec3::splat(0.02))).min(Vec3::ONE);
                excess = (blended - own).max(Vec3::ZERO);
            }
            let tint = pack_tint(excess);
            let origin = Vec3::new(tile_origin.x + vx * 2.0 - 256.0, height,
                tile_origin.y + vz * 2.0 - 256.0);
            for part in parts.iter() {
                let key = (part.texture.as_ref().map(Handle::id), part.cutout);
                let (_, out) = merged.entry(key).or_insert_with(|| {
                    (part.texture.clone(), Merged { cutout: part.cutout, ..Default::default() })
                });
                let base = out.positions.len() as u32;
                for i in 0..part.positions.len() {
                    let p = origin + rotation * (Vec3::from_array(part.positions[i]) * scale);
                    out.positions.push(p.to_array());
                    out.normals.push(ground_normal.to_array());
                    out.uvs.push(part.uvs[i]);
                    out.tints.push(tint);
                    // The client multiplies in gamma space; the mesh colour is linear.
                    let c: [f32; 3] = std::array::from_fn(|k| {
                        (gamma(part.colors[i][k]) * ground[k]).powf(2.2)
                    });
                    out.colors.push([c[0], c[1], c[2], 1.0]);
                }
                out.indices.extend(part.indices.iter().map(|i| base + i));
            }
        }
        if waiting {
            // Models still loading; this cell is retried next frame.
            break;
        }
        built += 1;
        if log_counts {
            bevy::log::info!("clutter cell {cell}: trials {trials}, max density {max_density}, placed {placed}");
            for (key, count) in &by_model {
                bevy::log::info!("  {count:5} x {key}");
            }
        }
        let mut entities = Vec::new();
        for (key, (texture, data)) in merged {
            let material = field.materials.entry(key).or_insert_with(|| {
                field_materials.add(ExtendedMaterial {
                    base: StandardMaterial {
                        base_color_texture: texture,
                        alpha_mode: if data.cutout { AlphaMode::Mask(0.5) } else { AlphaMode::Opaque },
                        cull_mode: None,
                        ..default()
                    },
                    extension: ClutterFieldExt::default(),
                })
            }).clone();
            let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD);
            mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, data.positions);
            mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, data.normals);
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, data.uvs);
            mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, data.tints);
            mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, data.colors);
            mesh.insert_indices(Indices::U32(data.indices));
            entities.push(commands.spawn((
                Mesh3d(meshes.add(mesh)),
                MeshMaterial3d(material),
                Transform::default(),
                NotShadowCaster,
                crate::view_filters::ClutterPart,
            )).id());
        }
        field.cells.insert(cell, entities);
        field.instances.insert(cell, placed);
    }
    drop((painted, tints));
    field.edited_paint = edited_paint;
    field.edited_tint = edited_tint;
}

/// A tile, its heights, its painted weights and its ground colour.
pub(crate) type Ground<'a> = (&'a RawArea, &'a HeightGrid, Option<&'a [u8]>, Option<&'a [u8]>);

/// Ground colour of a tile's tint pixels (65 x 65 per cell), 1 being neutral.
fn tint_at(tint: &[u8], cell: usize, x: usize, z: usize) -> Option<Vec3> {
    let row = (cell / 16 * SPLAT_CELL_SAMPLES + z) * 16 * SPLAT_CELL_SAMPLES;
    let at = (row + cell % 16 * SPLAT_CELL_SAMPLES + x) * 4;
    tint.get(at..at + 3).map(|c| Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32) / 128.0)
}

/// Cells whose plants can differ between two states of a tile.
pub(crate) fn changed_cells(old: Ground, new: Ground) -> Vec<usize> {
    let side = SPLAT_CELL_SAMPLES * 4;
    (0..256).filter(|&cell| {
        let (cx, cz) = (cell % 16, cell / 16);
        let blocks = match (&old.0.cells[cell], &new.0.cells[cell]) {
            (Some(a), Some(b)) => a.blocks != b.blocks,
            (a, b) => a.is_some() != b.is_some(),
        };
        // The slope at the rim reaches one height sample further.
        blocks || ((cz * 16).saturating_sub(1)..=(cz * 16 + 17).min(256)).any(|z| {
            let start = z * 257 + (cx * 16).saturating_sub(1);
            let row = start..z * 257 + (cx * 16 + 18).min(257);
            old.1.heights[row.clone()] != new.1.heights[row]
        }) || (0..SPLAT_CELL_SAMPLES).any(|z| {
            let start = ((cz * SPLAT_CELL_SAMPLES + z) * 16 + cx) * side;
            let row = start..start + side;
            let weights = match (old.2, new.2) {
                (Some(a), Some(b)) => a[row.clone()] != b[row.clone()],
                (Some(one), None) | (None, Some(one)) => one[row.clone()].iter().any(|&v| v != 0),
                (None, None) => false,
            };
            weights || matches!((old.3, new.3), (Some(a), Some(b)) if a.len() == b.len() && a[row.clone()] != b[row])
        })
    }).collect()
}

/// The client's layer weights: `(height scale * blend)^2`, scaled so their sum
/// stays the sum of the raw blend weights.
fn layer_weights(cell: &AreaCell, cell_index: usize, x: f32, z: f32, scales: [f32; 4],
                 painted: Option<&[u8]>) -> [f32; 4] {
    let (ix, iz) = (x.floor().min(63.0) as usize, z.floor().min(63.0) as usize);
    let (tx, tz) = (x - ix as f32, z - iz as f32);
    let at = |x, z| painted
        .and_then(|overlay| crate::terrain_paint::overlay_weights(overlay, cell_index, x, z))
        .or_else(|| cell.compressed_weights(x, z));
    let raw = match (at(ix, iz), at(ix + 1, iz), at(ix, iz + 1), at(ix + 1, iz + 1)) {
        (Some(a), Some(b), Some(c), Some(d)) => std::array::from_fn(|k| {
            let top = a[k] + (b[k] - a[k]) * tx;
            let bottom = c[k] + (d[k] - c[k]) * tx;
            (top + (bottom - top) * tz).max(0.0)
        }),
        _ => blended_weights(cell, cell_index, x, z, None).unwrap_or([1.0, 0.0, 0.0, 0.0]),
    };
    shaped_weights(raw, scales)
}

fn shaped_weights(raw: [f32; 4], scales: [f32; 4]) -> [f32; 4] {
    let squared: [f32; 4] = std::array::from_fn(|k| (raw[k] * scales[k]).powi(2));
    let total: f32 = squared.iter().sum();
    if total <= 0.0 || !total.is_finite() {
        return [0.0; 4];
    }
    let sum: f32 = raw.iter().sum();
    squared.map(|w| w * sum / total)
}

fn copy_part(mesh: &Mesh, material: &StandardMaterial) -> Option<Part> {
    let positions = mesh.attribute(Mesh::ATTRIBUTE_POSITION)?.as_float3()?.to_vec();
    let uvs: Vec<[f32; 2]> = match mesh.attribute(Mesh::ATTRIBUTE_UV_0) {
        Some(VertexAttributeValues::Float32x2(uvs)) =>
            uvs.iter().map(|uv| material.uv_transform.transform_point2(Vec2::from_array(*uv)).to_array()).collect(),
        // Only plants of own maps come without: a plain colour.
        _ => vec![[0.0; 2]; positions.len()],
    };
    let base = material.base_color.to_linear();
    let colors = match mesh.attribute(Mesh::ATTRIBUTE_COLOR) {
        Some(VertexAttributeValues::Float32x4(c)) => c.iter()
            .map(|c| [c[0] * base.red, c[1] * base.green, c[2] * base.blue]).collect(),
        _ => vec![[base.red, base.green, base.blue]; positions.len()],
    };
    let indices = match mesh.indices()? {
        Indices::U32(i) => i.clone(),
        Indices::U16(i) => i.iter().map(|&i| u32::from(i)).collect(),
    };
    Some(Part {
        texture: material.base_color_texture.clone(),
        cutout: !matches!(material.alpha_mode, AlphaMode::Opaque),
        positions, uvs, colors, indices,
    })
}

fn average_colour(index: &wildstar_formats::assets::AssetIndex, path: &str) -> Option<Vec3> {
    let asset = index.resolve(path)?;
    let image = wildstar_formats::tex::decode_tex(&std::fs::read(&asset.path).ok()?, 64).ok()?;
    let mut sum = Vec3::ZERO;
    for pixel in image.rgba.chunks_exact(4) {
        sum += Vec3::new(f32::from(pixel[0]), f32::from(pixel[1]), f32::from(pixel[2]));
    }
    let count = (image.width * image.height).max(1) as f32;
    Some(sum / (255.0 * count))
}

fn sync_lighting(
    sky: Res<crate::sky::SkyManager>,
    state: Res<ParaWorldState>,
    ramps: Res<crate::terrain_splat::MaterialRamps>,
    mut materials: ResMut<Assets<ClutterFieldMaterial>>,
) {
    let Some(eval) = sky.current_evaluated.as_ref() else { return };
    let ramp = ramps.handle().filter(|_| !crate::shot::ramps_disabled());
    let params = ClutterFieldParams {
        sh: eval.lighting_sh,
        lighting: Vec4::new(state.ambient_light_scale.clamp(0.001, 2.0),
            f32::from(u8::from(ramp.is_some())), 0.0, 0.0),
        tint: Vec4::new(state.clutter_tint_add, 0.0, 0.0, 0.0),
    };
    let stale: Vec<_> = materials.iter()
        .filter(|(_, m)| m.extension.params != params || m.extension.ramps != ramp)
        .map(|(id, _)| id).collect();
    for id in stale {
        if let Some(mut m) = materials.get_mut(id) {
            m.extension.params = params;
            m.extension.ramps = ramp.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_cells_a_stroke_reached_grow_new_plants() {
        let area = RawArea { version: 0, compressed: false, original: Vec::new(), chunks: Vec::new(),
            cells: vec![None; 256], lod_prefix: None };
        let grid = |raised: Option<usize>| {
            let mut heights = vec![0.0; 257 * 257];
            if let Some(at) = raised { heights[at] = 1.0; }
            HeightGrid { heights, present: vec![true; 257 * 257], cells: 256, min: 0.0, max: 1.0 }
        };
        let flat = grid(None);
        let side = SPLAT_CELL_SAMPLES * 16 * 4;
        let mut paint = vec![0u8; side * SPLAT_CELL_SAMPLES * 16];
        assert!(changed_cells((&area, &flat, None, None), (&area, &flat, Some(&paint), None)).is_empty());
        // One texel in the second cell of the second row.
        paint[side * SPLAT_CELL_SAMPLES + SPLAT_CELL_SAMPLES * 4] = 255;
        assert_eq!(changed_cells((&area, &flat, None, None), (&area, &flat, Some(&paint), None)), [17]);
        assert_eq!(changed_cells((&area, &flat, Some(&paint), None), (&area, &flat, None, None)), [17]);
        // So does a new ground colour, which the plants take over.
        let side = 16 * SPLAT_CELL_SAMPLES;
        let grey = vec![128u8; side * side * 4];
        let mut tint = grey.clone();
        tint[((SPLAT_CELL_SAMPLES + 3) * side + SPLAT_CELL_SAMPLES + 2) * 4 + 1] = 64;
        assert_eq!(changed_cells((&area, &flat, None, Some(&grey)), (&area, &flat, None, Some(&tint))), [17]);
        assert_eq!(tint_at(&tint, 17, 2, 3), Some(Vec3::new(1.0, 0.5, 1.0)));
        // A height on a shared corner belongs to four cells.
        assert_eq!(changed_cells((&area, &flat, None, None), (&area, &grid(Some(16 * 257 + 16)), None, None)), [0, 1, 16, 17]);
    }

    #[test]
    fn an_empty_slot_hands_its_weight_to_the_others() {
        let weights = shaped_weights([0.6, 0.4, 0.0, 0.0], [0.001, 1.0, 1.0, 1.0]);
        assert!(weights[0] < 0.01 && weights[1] > 0.99, "{weights:?}");
    }

    #[test]
    fn first_cell_of_a_tile_is_aligned_to_the_world_grid() {
        assert_eq!(first_cell(Vec2::new(256.0, 256.0)), IVec2::ZERO);
        assert_eq!(first_cell(Vec2::new(-1280.0, -4864.0)), IVec2::new(-48, -160));
    }
}
