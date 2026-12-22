//! Water from the GtAW subchunks, drawn like LandWaterPS with the four
//! `WorldWaterLayer`s named in each surface header.
use std::collections::{BTreeMap, HashMap};

use bevy::asset::{embedded_asset, RenderAssetUsages};
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::light::NotShadowCaster;
use bevy::mesh::{Indices, MeshVertexBufferLayoutRef, PrimitiveTopology};
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::{AsBindGroup, Extent3d, RenderPipelineDescriptor, ShaderType,
    SpecializedMeshPipelineError, TextureDimension, TextureFormat};
use bevy::shader::ShaderRef;
use wildstar_formats::area::WaterBody;
use wildstar_formats::assets::AssetIndex;
use wildstar_formats::tbl::{Table, Value};

const TEXTURE_SIDE: usize = 512;

#[derive(Clone, Copy, Debug, Default, PartialEq, ShaderType, Reflect)]
pub struct WaterParams {
    pub uv: [Vec4; 4],
    pub osc: [Vec4; 4],
    pub weight: [Vec4; 4],
    pub sh: [Vec4; 9],
    pub lighting: Vec4,
}

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct WaterMaterial {
    #[uniform(0)]
    params: WaterParams,
    #[texture(1)]
    #[sampler(9)]
    colour_0: Handle<Image>,
    #[texture(2)]
    colour_1: Handle<Image>,
    #[texture(3)]
    colour_2: Handle<Image>,
    #[texture(4)]
    colour_3: Handle<Image>,
    #[texture(5)]
    normal_0: Handle<Image>,
    #[texture(6)]
    normal_1: Handle<Image>,
    #[texture(7)]
    normal_2: Handle<Image>,
    #[texture(8)]
    normal_3: Handle<Image>,
}

impl Material for WaterMaterial {
    fn fragment_shader() -> ShaderRef {
        "embedded://ParaWorldEditor/water.wesl".into()
    }
    fn alpha_mode(&self) -> AlphaMode {
        AlphaMode::Premultiplied
    }
    fn enable_shadows() -> bool {
        false
    }
    fn specialize(
        _: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        _: &MeshVertexBufferLayoutRef,
        _: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        // The surfaces are visible from both sides.
        descriptor.primitive.cull_mode = None;
        Ok(())
    }
}

/// Parent of all water surfaces of a tile.
#[derive(Component)]
pub struct ParaWorldWater;

/// The `WorldWaterLayer` ids of one surface mesh.
#[derive(Component, Clone, Copy)]
pub struct WaterLayers([u32; 4]);

pub struct WaterSurfaces {
    groups: Vec<([u32; 4], Mesh)>,
}

/// One mesh per distinct set of layers.
pub fn water_surfaces(bodies: &[WaterBody]) -> Option<WaterSurfaces> {
    #[derive(Default)]
    struct Group {
        positions: Vec<[f32; 3]>,
        normals: Vec<[f32; 3]>,
        uvs: Vec<[f32; 2]>,
        depths: Vec<[f32; 2]>,
        weights: Vec<[f32; 4]>,
        indices: Vec<u32>,
    }
    let mut groups: BTreeMap<[u32; 4], Group> = BTreeMap::new();
    for body in bodies {
        if body.vertices.is_empty() || body.indices.is_empty() {
            continue;
        }
        let ids = std::array::from_fn(|k| {
            u32::from_le_bytes(body.header[4 + k * 4..8 + k * 4].try_into().unwrap())
        });
        let group = groups.entry(ids).or_default();
        let base = group.positions.len() as u32;
        for v in &body.vertices {
            group.positions.push(v.position);
            group.normals.push(v.normal);
            group.uvs.push(v.uv);
            let depth = f32::from_le_bytes(v.raw[0x3c..0x40].try_into().unwrap());
            group.depths.push([if depth.is_finite() { depth } else { 1.0 }, 0.0]);
            group.weights.push(std::array::from_fn(|k| f32::from(v.raw[0x44 + k]) / 255.0));
        }
        group.indices.extend(body.indices.iter().map(|&i| base + i));
    }
    let groups: Vec<_> = groups.into_iter().map(|(ids, g)| {
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, g.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, g.normals);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, g.uvs);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, g.depths);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, g.weights);
        mesh.insert_indices(Indices::U32(g.indices));
        (ids, mesh)
    }).collect();
    (!groups.is_empty()).then_some(WaterSurfaces { groups })
}

pub fn spawn_water(commands: &mut Commands, meshes: &mut Assets<Mesh>, surfaces: WaterSurfaces) -> Entity {
    commands
        .spawn((ParaWorldWater, Transform::default(), Visibility::default()))
        .with_children(|parent| {
            for (ids, mesh) in surfaces.groups {
                parent.spawn((
                    WaterLayers(ids),
                    Mesh3d(meshes.add(mesh)),
                    Transform::default(),
                    NotShadowCaster,
                ));
            }
        })
        .id()
}

#[derive(Clone)]
struct Layer {
    colour: String,
    normal: String,
    uv: Vec4,
    osc: Vec4,
    weight: Vec4,
}

#[derive(Default)]
struct WaterCache {
    root: String,
    layers: HashMap<u32, Layer>,
    textures: HashMap<(String, bool), Handle<Image>>,
    materials: HashMap<[u32; 4], Handle<WaterMaterial>>,
}

fn load_layers(index: &AssetIndex) -> Option<HashMap<u32, Layer>> {
    let file = index.resolve("DB/WorldWaterLayer.tbl")
        .or_else(|| index.find_name("WorldWaterLayer.tbl").into_iter().next())?;
    let table = Table::read_file(&file.path).ok()?;
    let mut layers = HashMap::new();
    for row in &table.rows {
        let number = |name: &str| table.get(row, name).and_then(Value::as_float).unwrap_or(0.0);
        let text = |name: &str| table.get(row, name).and_then(Value::as_text).unwrap_or("").to_string();
        let Some(id) = table.get(row, "ID").and_then(Value::as_id) else { continue };
        let (scale, rotation) = (number("Scale"), number("Rotation"));
        layers.insert(id, Layer {
            colour: text("RippleColorTex"),
            normal: text("RippleNormalTex"),
            uv: Vec4::new(rotation.cos() * scale, rotation.sin() * scale, number("Speed"), 0.0),
            osc: Vec4::new(number("OscFrequency"), number("OscMagnitude"),
                number("OscRotation"), number("OscPhase")),
            weight: Vec4::new(number("OscMinLayerWeight"), number("OscMaxLayerWeight"),
                number("OscLayerWeightPhase"), 0.0),
        });
    }
    Some(layers)
}

/// Decoded texture with a box-filtered mip chain; the channels stay as stored.
fn load_texture(index: &AssetIndex, path: &str, srgb: bool) -> Option<Image> {
    let asset = index.resolve(path)?;
    let decoded = wildstar_formats::tex::decode_tex(&std::fs::read(&asset.path).ok()?, TEXTURE_SIDE).ok()?;
    let (mut width, mut height) = (decoded.width, decoded.height);
    let mut level = decoded.rgba;
    let mut data = level.clone();
    let mut levels = 1;
    while width > 1 || height > 1 {
        let (w, h) = ((width / 2).max(1), (height / 2).max(1));
        let mut next = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                for c in 0..4 {
                    let at = |dx: usize, dy: usize| {
                        let (sx, sy) = ((x * 2 + dx).min(width - 1), (y * 2 + dy).min(height - 1));
                        u32::from(level[(sy * width + sx) * 4 + c])
                    };
                    next[(y * w + x) * 4 + c] = ((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1) + 2) / 4) as u8;
                }
            }
        }
        data.extend_from_slice(&next);
        (width, height, level) = (w, h, next);
        levels += 1;
    }
    let size = Extent3d { width: decoded.width as u32, height: decoded.height as u32, depth_or_array_layers: 1 };
    let format = if srgb { TextureFormat::Rgba8UnormSrgb } else { TextureFormat::Rgba8Unorm };
    let mut image = Image::new_uninit(size, TextureDimension::D2, format, RenderAssetUsages::default());
    image.data = Some(data);
    image.texture_descriptor.mip_level_count = levels;
    image.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: bevy::image::ImageFilterMode::Linear,
        ..default()
    });
    Some(image)
}

/// Gives new surface meshes their material once the client files are indexed.
fn assign_materials(
    mut commands: Commands,
    client: Res<crate::client_data::ClientFiles>,
    mut cache: Local<WaterCache>,
    waiting: Query<(Entity, &WaterLayers), Without<MeshMaterial3d<WaterMaterial>>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<WaterMaterial>>,
) {
    let Some(index) = client.index.as_deref() else { return };
    if cache.root != client.root_text {
        *cache = WaterCache { root: client.root_text.clone(), layers: load_layers(index).unwrap_or_default(),
            ..default() };
    }
    let cache = &mut *cache;
    for (entity, ids) in &waiting {
        let material = match cache.materials.get(&ids.0) {
            Some(material) => material.clone(),
            None => {
                let mut params = WaterParams::default();
                let mut colours: [Handle<Image>; 4] = Default::default();
                let mut normals: [Handle<Image>; 4] = Default::default();
                for k in 0..4 {
                    // An empty slot gets a clear texel and a flat normal.
                    let layer = cache.layers.get(&ids.0[k]).cloned();
                    if let Some(layer) = &layer {
                        (params.uv[k], params.osc[k], params.weight[k]) = (layer.uv, layer.osc, layer.weight);
                    }
                    for (is_colour, slot) in [(true, &mut colours[k]), (false, &mut normals[k])] {
                        let path = layer.as_ref()
                            .map(|l| if is_colour { l.colour.clone() } else { l.normal.clone() })
                            .unwrap_or_default();
                        *slot = cache.textures.entry((path.clone(), is_colour)).or_insert_with(|| {
                            images.add(load_texture(index, &path, is_colour).unwrap_or_else(|| {
                                let texel = if is_colour { [0u8; 4] } else { [128, 128, 255, 128] };
                                Image::new(Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                                    TextureDimension::D2, texel.to_vec(), TextureFormat::Rgba8Unorm,
                                    RenderAssetUsages::default())
                            }))
                        }).clone();
                    }
                }
                let [colour_0, colour_1, colour_2, colour_3] = colours;
                let [normal_0, normal_1, normal_2, normal_3] = normals;
                let material = materials.add(WaterMaterial {
                    params, colour_0, colour_1, colour_2, colour_3, normal_0, normal_1, normal_2, normal_3,
                });
                cache.materials.insert(ids.0, material.clone());
                material
            }
        };
        commands.entity(entity).try_insert(MeshMaterial3d(material));
    }
}

fn sync_lighting(
    sky: Res<crate::sky::SkyManager>,
    state: Res<crate::ParaWorldState>,
    mut materials: ResMut<Assets<WaterMaterial>>,
) {
    let eval = sky.current_evaluated.as_ref();
    let tint = if state.water_tool.true_look { 0.0 } else { 1.0 };
    let lighting = Vec4::new(state.ambient_light_scale.clamp(0.001, 2.0), tint, 0.0, 0.0);
    let stale: Vec<_> = materials.iter()
        .filter(|(_, m)| eval.is_some_and(|e| m.params.sh != e.lighting_sh) || m.params.lighting != lighting)
        .map(|(id, _)| id).collect();
    for id in stale {
        if let Some(mut m) = materials.get_mut(id) {
            if let Some(eval) = eval {
                m.params.sh = eval.lighting_sh;
            }
            m.params.lighting = lighting;
        }
    }
}

pub struct WaterPlugin;
impl Plugin for WaterPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "water.wesl");
        app.add_plugins(MaterialPlugin::<WaterMaterial>::default())
            .add_systems(Update, (assign_materials, sync_lighting));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wildstar_formats::area::WaterVertex;

    #[test]
    fn surfaces_are_grouped_by_their_layer_ids() {
        let body = |layer: u32| {
            let mut header = [0u8; 80];
            header[4..8].copy_from_slice(&layer.to_le_bytes());
            let mut raw = [0u8; 72];
            raw[0x44] = 255;
            let vertex = WaterVertex { position: [0.0; 3], normal: [0.0, 1.0, 0.0], uv: [0.0; 2], raw };
            WaterBody { header, min: [0.0; 3], max: [0.0; 3], indices: vec![0, 0, 0], vertices: vec![vertex] }
        };
        let surfaces = water_surfaces(&[body(1), body(2), body(1)]).unwrap();
        assert_eq!(surfaces.groups.len(), 2);
        assert_eq!(surfaces.groups[0].0, [1, 0, 0, 0]);
    }
}
