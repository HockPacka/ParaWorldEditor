//! World prop instances for WildStar pORP / PORP chunks.
//! `.m3` / `.i3` models are read natively from the ClientData index; every texture
//! path stored in the model metadata is resolved through the same index.
use std::collections::HashMap;
use std::sync::Mutex;

use bevy::asset::RenderAssetUsages;
use bevy::pbr::ExtendedMaterial;
use bevy::mesh::{Indices, Mesh, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use wildstar_formats::area::AreaProp;
use wildstar_formats::assets::{virtual_key, AssetIndex};
use wildstar_formats::tex::{decode_tex, normal::{classify_m3_normal_encoding, classify_normal_encoding, convert_normal_image}};
use wildstar_formats::{i3, m3};
use crate::m3_layers::{M3_LAYER_WEIGHTS, M3LayerMaterial, extension_for};

/// Model files above this size are not loaded synchronously.
const MAX_MODEL_BYTES: u64 = 64 * 1024 * 1024;
/// Triangles kept per prop model.
const MAX_MODEL_TRIANGLES: usize = 400_000;
/// Only one previously uncached model is decoded per frame by `resolve_deferred_props`.
/// All cached instances can still be attached in the same frame without disk or decode work.
const MODEL_LOADS_PER_FRAME: usize = 1;
/// Longest edge of a decoded prop texture.
const MAX_TEXTURE_SIZE: usize = 512;

/// Placement of an `Art\Light\Atmospherics` model (additive light-ray / glow cards).
#[derive(Component)]
pub struct AtmosphericCard;

pub(crate) fn is_atmospheric_card(path: &str) -> bool {
    path.replace('/', "\\").to_ascii_lowercase().starts_with("art\\light\\atmospherics\\")
}

/// Editor switch: show or hide the light-ray cards without touching the area data.
pub fn sync_atmospheric_cards(
    state: Res<crate::ParaWorldState>,
    mut cards: Query<&mut Visibility, (With<AtmosphericCard>, Without<PendingPropModel>,
        Without<crate::prop_edit::Removed>)>,
) {
    let wanted = if state.atmospheric_cards { Visibility::Inherited } else { Visibility::Hidden };
    for mut visibility in &mut cards {
        visibility.set_if_neq(wanted);
    }
}

#[derive(Component)]
#[allow(dead_code)]
pub struct PropMarker {
    pub index: usize,
    pub model_path: Option<String>,
}

/// Hidden prop root whose model still needs a bounded, incremental load.
#[derive(Component)]
pub struct PendingPropModel;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ModelKind {
    M3,
    I3,
}

/// Blend behaviour of a model material (M3 header +0x14; I3 decal kind).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PropBlend {
    Opaque,
    Cutout,
    Alpha,
    Add,
    Multiply,
}
impl PropBlend {
    fn alpha_mode(self) -> AlphaMode {
        match self {
            Self::Opaque => AlphaMode::Opaque,
            Self::Cutout => AlphaMode::Mask(0.5),
            Self::Alpha => AlphaMode::Blend,
            Self::Add => AlphaMode::Add,
            Self::Multiply => AlphaMode::Multiply,
        }
    }
}

/// Material description read from the model metadata, before textures are loaded.
#[derive(Clone, Debug)]
pub(crate) struct PartMaterial {
    pub(crate) color: Option<String>,
    pub(crate) normal: Option<String>,
    pub(crate) blend: PropBlend,
    pub(crate) opacity: f32,
    pub(crate) gloss: f32,
    pub(crate) glow: f32,
    pub(crate) color_mod: [f32; 3],
    pub(crate) is_effect: bool,
    pub(crate) double_sided: bool,
    pub(crate) overlays: Vec<MaterialOverlay>,
}

/// Colour overlay record from the original M3 material layer table.
#[derive(Clone, Debug)]
pub(crate) struct MaterialOverlay {
    pub(crate) colour: Option<String>,
    pub(crate) normal: Option<String>,
    pub(crate) opacity: f32,
    pub(crate) color_mod: [f32; 3],
}
impl PartMaterial {
    fn plain(color: Option<String>, normal: Option<String>) -> Self {
        Self { color, normal, blend: PropBlend::Opaque, opacity: 1.0, gloss: 0.0, glow: 0.0, color_mod: [1.0; 3], is_effect: false, double_sided: false, overlays: Vec::new() }
    }
}

#[derive(Clone)]
pub(crate) struct ModelPart {
    pub(crate) mesh: Handle<Mesh>,
    pub(crate) material: Handle<StandardMaterial>,
    /// Uses the GPU multi-layer shader for M3 props/viewer when present.
    pub(crate) layered: Option<Handle<M3LayerMaterial>>,
    pub(crate) animation: Option<std::sync::Arc<crate::prop_anim::PartAnimation>>,
}

#[derive(Clone)]
pub(crate) struct CachedModel {
    pub(crate) parts: Vec<ModelPart>,
}

/// Build a tangent frame from the original M3/I3 triangles and UV0.
/// Bevy's normal mapper needs the signed UV-handedness in tangent.w.
pub(crate) fn generate_fast_tangents(mesh: &mut Mesh) {
    let tangents = {
        let Some(positions) = mesh.attribute(Mesh::ATTRIBUTE_POSITION).and_then(|a| a.as_float3()) else { return; };
        let Some(normals) = mesh.attribute(Mesh::ATTRIBUTE_NORMAL).and_then(|a| a.as_float3()) else { return; };
        let Some(VertexAttributeValues::Float32x2(uvs)) = mesh.attribute(Mesh::ATTRIBUTE_UV_0) else { return; };
        let Some(Indices::U32(indices)) = mesh.indices() else { return; };
        wildstar_formats::tangents::generate_tangents(positions, normals, uvs, indices)
    };
    if let Some(tangents) = tangents {
        mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, tangents);
    }
}

/// Decoded prop models, textures and metadata reports by virtual path.
#[derive(Default)]
pub struct PropModelCache {
    models: Mutex<HashMap<String, Option<CachedModel>>>,
    textures: Mutex<HashMap<String, Option<Handle<Image>>>>,
    normal_maps: Mutex<HashMap<(String, bool), Option<Handle<Image>>>>,
    reports: Mutex<HashMap<String, Vec<String>>>,
}

/// Geometry of one draw part (vertices are remapped so parts do not duplicate the whole buffer).
#[derive(Default)]
pub(crate) struct PartGeometry {
    pub(crate) positions: Vec<[f32; 3]>,
    pub(crate) skin_sources: Vec<(u32, u16)>,
    normals: Vec<[f32; 3]>,
    tangents: Vec<[f32; 4]>,
    uvs: Vec<[f32; 2]>,
    uv1: Vec<[f32; 2]>,
    colors: Vec<[f32; 4]>,
    layer_weights: Vec<[f32; 4]>,
    pub(crate) indices: Vec<u32>,
    // A sector can have any u32 vertex index; use the full 64-bit (sector,index) key.
    remap: HashMap<u64, u32>,
}
impl PartGeometry {
    pub(crate) fn fade_open_edges(&mut self) {
        let mut triangles = std::collections::HashSet::new();
        let mut edge_uses = HashMap::new();
        for indices in self.indices.chunks_exact(3) {
            let mut face = [indices[0], indices[1], indices[2]];
            face.sort_unstable();
            let [a, b, c] = face;
            // The cirrus mesh contains both windings of each face.
            if a != b && b != c && triangles.insert(face) {
                for edge in [(a, b), (a, c), (b, c)] {
                    *edge_uses.entry(edge).or_insert(0_u32) += 1;
                }
            }
        }
        for ((a, b), uses) in edge_uses {
            if uses == 1 {
                self.colors[a as usize][3] = 0.0;
                self.colors[b as usize][3] = 0.0;
            }
        }
    }

    pub(crate) fn push_vertex(&mut self, source: u64, pos: [f32; 3], normal: [f32; 3],
        uv: [f32; 2], uv1: [f32; 2], color: [f32; 4]) -> u32 {
        if let Some(&i) = self.remap.get(&source) {
            return i;
        }
        let i = self.positions.len() as u32;
        self.positions.push(pos);
        self.normals.push(normal);
        self.uvs.push(uv);
        self.uv1.push(uv1);
        self.colors.push(color);
        self.remap.insert(source, i);
        i
    }
    pub(crate) fn into_mesh(self) -> Mesh {
        let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, self.positions);
        mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals);
        if !self.tangents.is_empty() && self.tangents.len() == mesh.count_vertices() {
            mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, self.tangents);
        }
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs);
        mesh.insert_attribute(Mesh::ATTRIBUTE_UV_1, self.uv1);
        mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, self.colors);
        if !self.layer_weights.is_empty() {
            mesh.insert_attribute(M3_LAYER_WEIGHTS, self.layer_weights);
        }
        mesh.insert_indices(Indices::U32(self.indices));
        mesh
    }
}

/// Model UVs tile; the default sampler would clamp.
pub(crate) fn repeat_sampler() -> ImageSampler {
    ImageSampler::Descriptor(ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        anisotropy_clamp: 8,
        ..default()
    })
}

fn model_texture_impl(bytes: &[u8], normal_model: Option<ModelKind>, srgb: bool) -> Option<Image> {
    let mut level = decode_tex(bytes, MAX_TEXTURE_SIZE).ok()?;
    if normal_model.is_some() && (level.width <= 8 || level.height <= 8) {
        return None;
    }
    let encoding = normal_model.map(|kind| match kind {
        ModelKind::M3 => classify_m3_normal_encoding(&level),
        ModelKind::I3 => classify_normal_encoding(&level),
    });
    let size = Extent3d {
        width: level.width as u32,
        height: level.height as u32,
        depth_or_array_layers: 1,
    };
    let format = if srgb { TextureFormat::Rgba8UnormSrgb } else { TextureFormat::Rgba8Unorm };
    let mut image = Image::new_uninit(size, TextureDimension::D2, format, RenderAssetUsages::default());
    image.sampler = repeat_sampler();
    let mut pixels = Vec::new();
    let mut levels = 0;
    loop {
        if let Some(encoding) = encoding {
            convert_normal_image(&mut level, encoding);
        }
        pixels.extend_from_slice(&level.rgba);
        levels += 1;
        if level.width == 1 && level.height == 1 {
            break;
        }
        let next_size = ((level.width / 2).max(1), (level.height / 2).max(1));
        let Ok(next) = decode_tex(bytes, next_size.0.max(next_size.1)) else { break };
        if (next.width, next.height) != next_size {
            break;
        }
        level = next;
    }
    image.data = Some(pixels);
    image.texture_descriptor.mip_level_count = levels;
    Some(image)
}

fn model_texture(bytes: &[u8]) -> Option<Image> {
    model_texture_impl(bytes, None, true)
}

/// Cloud red/green channels are LUT/highlight data, not sRGB diffuse colour.
pub(crate) fn model_data_texture(bytes: &[u8]) -> Option<Image> {
    let mut image = model_texture_impl(bytes, None, false)?;
    if let ImageSampler::Descriptor(sampler) = &mut image.sampler {
        sampler.address_mode_u = ImageAddressMode::ClampToEdge;
        sampler.address_mode_v = ImageAddressMode::ClampToEdge;
    }
    Some(image)
}

/// Translate the WildStar material parameters (docs/m3_materials.md) to a StandardMaterial:
/// colorMod -> base colour, opacity -> alpha, gloss -> roughness, glow -> emissive, blend -> alpha mode.
pub(crate) fn standard_material(
    kind: ModelKind,
    desc: &PartMaterial,
    color: Option<Handle<Image>>,
    normal: Option<Handle<Image>>,
) -> StandardMaterial {
    let tint = if color.is_some() {
        Color::WHITE
    } else if kind == ModelKind::M3 {
        Color::srgb(0.55, 0.65, 0.8)
    } else {
        Color::srgb(0.78, 0.7, 0.55)
    };
    let base = tint.to_linear();
    let glow = desc.glow.max(0.0);
    let is_additive = desc.blend == PropBlend::Add;
    let is_unlit = desc.is_effect || is_additive;

    // For additive/effect materials, scale RGB by opacity so inactive/low-opacity effect keyframes don't blast full white
    let base_rgb = if is_additive {
        [
            base.red * desc.color_mod[0].min(1.5) * desc.opacity,
            base.green * desc.color_mod[1].min(1.5) * desc.opacity,
            base.blue * desc.color_mod[2].min(1.5) * desc.opacity,
        ]
    } else {
        [
            base.red * desc.color_mod[0].min(1.5),
            base.green * desc.color_mod[1].min(1.5),
            base.blue * desc.color_mod[2].min(1.5),
        ]
    };

    // In WildStar, `glow` (0x48) is masked by the texture's glow channel rather than flooding the entire diffuse map;
    // keep non-effect prop emissive subtle so snow and rock props with a small glow scalar do not blast pure white.
    let emissive_scale = if is_unlit { glow * 0.35 } else { glow * 0.05 };
    let emissive = if emissive_scale > 0.001 {
        LinearRgba::rgb(
            desc.color_mod[0].min(1.5) * emissive_scale,
            desc.color_mod[1].min(1.5) * emissive_scale,
            desc.color_mod[2].min(1.5) * emissive_scale,
        )
    } else {
        LinearRgba::BLACK
    };

    StandardMaterial {
        base_color: Color::linear_rgba(
            base_rgb[0],
            base_rgb[1],
            base_rgb[2],
            desc.opacity,
        ),
        base_color_texture: color.clone(),
        normal_map_texture: normal,
        perceptual_roughness: if is_unlit { 1.0 } else { (1.0 - desc.gloss).clamp(0.15, 1.0) },
        emissive,
        emissive_texture: if emissive_scale > 0.001 { color } else { None },
        alpha_mode: desc.blend.alpha_mode(),
        unlit: is_unlit,
        cull_mode: if kind == ModelKind::M3 && !desc.double_sided {
            Some(bevy::render::render_resource::Face::Back)
        } else {
            None
        },
        double_sided: kind == ModelKind::M3 && desc.double_sided,
        ..default()
    }
}

pub(crate) fn read_asset(index: &AssetIndex, path: &str) -> Option<Vec<u8>> {
    let file = index.resolve(path)?;
    if std::fs::metadata(&file.path).ok()?.len() > MAX_MODEL_BYTES {
        return None;
    }
    std::fs::read(&file.path).ok()
}

/// One geometry per material of the model, with the material properties of the model metadata.
pub(crate) fn m3_geometry(data: &[u8]) -> Result<Vec<(PartGeometry, PartMaterial)>, String> {
    let model = m3::read_m3(data)?;
    Ok(m3_model_geometry(&model, false)?.into_iter()
        .map(|(geometry, material)| (geometry, m3_part_material(&model, material))).collect())
}

pub(crate) fn m3_model_geometry(
    model: &m3::M3Model, skin: bool,
) -> Result<Vec<(PartGeometry, u16)>, String> {
    if model.visible_indices().len() / 3 > MAX_MODEL_TRIANGLES {
        return Err("M3 too large".into());
    }
    let mut by_material: Vec<(u16, PartGeometry)> = Vec::new();
    for mesh in model.meshes.iter().filter(|m| m.is_visible_default(&model.mesh_display)) {
        let slot = match by_material.iter().position(|(m, _)| *m == mesh.material) {
            Some(i) => i,
            None => {
                by_material.push((mesh.material, PartGeometry::default()));
                by_material.len() - 1
            }
        };
        let geometry = &mut by_material[slot].1;
        let start = mesh.start_index as usize;
        for &ix in &model.indices[start..start + mesh.index_count as usize] {
            let v = model.vertices[ix as usize];
            // M3 ModelVS applies vertex color RGB * 2, while alpha is unscaled.
            let c = v.color0;
            let color = [c[0] as f32 / 128.0, c[1] as f32 / 128.0,
                c[2] as f32 / 128.0, c[3] as f32 / 255.0];
            let new_vertex = geometry.positions.len();
            let palette = if skin { u64::from(mesh.bone_start) } else { 0 };
            let source = (palette << 32) | u64::from(ix);
            let secondary_uv = if v.has_uv1 { v.uv1 } else { v.uv };
            let i = geometry.push_vertex(source, v.pos, v.normal, v.uv, secondary_uv, color);
            if i as usize == new_vertex {
                if let Some(tangent) = v.tangent {
                    geometry.tangents.push(tangent);
                }
                geometry.layer_weights.push(v.color1.map(|weight| f32::from(weight) / 255.0));
                if skin {
                    geometry.skin_sources.push((ix, mesh.bone_start));
                }
            }
            geometry.indices.push(i);
        }
    }
    let parts = by_material
        .into_iter()
        .filter(|(_, g)| !g.indices.is_empty())
        .map(|(material, geometry)| (geometry, material))
        .collect::<Vec<_>>();
    if parts.is_empty() {
        return Err("no drawable M3 geometry".into());
    }
    Ok(parts)
}

fn m3_part_material(model: &m3::M3Model, material: u16) -> PartMaterial {
    let name = |t: Option<usize>| t.and_then(|t| model.textures.get(t)).map(|t| t.name.clone());
    let default_material = m3::M3Material::default();
    let m = model.materials.get(material as usize).unwrap_or(&default_material);
    let blend = match m.blend {
        m3::M3Blend::Cutout => PropBlend::Cutout,
        m3::M3Blend::Alpha => PropBlend::Alpha,
        m3::M3Blend::Add | m3::M3Blend::AlphaAdd => PropBlend::Add,
        m3::M3Blend::Multiply | m3::M3Blend::Multiply2x => PropBlend::Multiply,
        m3::M3Blend::Opaque | m3::M3Blend::Special => PropBlend::Opaque,
    };
    // Opaque/Cutout props must remain lit even when bit 1 of `flags` is set;
    // only explicit effect materials (`material_type == 2`) or additive blends are unlit.
    let is_effect = m.material_type == 2 || blend == PropBlend::Add;
    PartMaterial {
        color: name(m.color_texture),
        normal: name(m.normal_texture),
        blend,
        opacity: m.opacity,
        gloss: m.gloss,
        glow: m.glow,
        color_mod: m.color_mod,
        is_effect,
        // The client disables culling for material flag 0x04.
        double_sided: m.flags & 4 != 0,
        overlays: m.layers.iter().skip(1).take(3).map(|layer| MaterialOverlay {
            colour: name(layer.color_texture),
            normal: name(layer.normal_texture),
            opacity: layer.opacity,
            color_mod: layer.color_mod,
        }).collect(),
    }
}

/// Geometry of a FEDI structure assembled from its FEDS sectors, or of a FEDS
/// file opened directly. Material pass and material index are distinct.
fn i3_geometry(index: &AssetIndex, model_path: &str, data: &[u8]) -> Result<Vec<(PartGeometry, PartMaterial)>, String> {
    let model = if i3::is_sector(data) { None } else { Some(i3::read_model(data)?) };
    let mut sectors: Vec<(usize, i3::SectorMesh)> = Vec::new();
    if let Some(model) = &model {
        for sector_index in 0..model.sectors.len() {
            let Some(path) = model.sector_path(model_path, sector_index) else { continue };
            let Some(bytes) = read_asset(index, &path) else { continue };
            let Ok(mesh) = i3::read_sector(&bytes) else { continue };
            sectors.push((sector_index, mesh));
        }
    } else {
        sectors.push((0, i3::read_sector(data)?));
    }
    if sectors.is_empty() {
        return Err("I3 has no readable sectors; check ClientData for the companion FEDS files".into());
    }

    // The first set is generally Default_Pass. Prefer it by name when present.
    let set = model.as_ref().and_then(|m| m.sets.iter()
        .find(|s| s.name.eq_ignore_ascii_case("Default_Pass"))
        .or_else(|| m.sets.first()));
    let mut by_material: Vec<((usize, usize), PartGeometry)> = Vec::new();
    let mut triangles = 0usize;
    for (sector, mesh) in &sectors {
        for sub in &mesh.submeshes {
            let (Some(material), Some(pass)) = (sub.material(), sub.pass()) else { continue };
            let key = (pass, material);
            let slot = match by_material.iter().position(|(m, _)| *m == key) {
                Some(i) => i,
                None => {
                    by_material.push((key, PartGeometry::default()));
                    by_material.len() - 1
                }
            };
            let geometry = &mut by_material[slot].1;
            for tri in sub.triangles() {
                if triangles >= MAX_MODEL_TRIANGLES {
                    return Err("I3 exceeds the supported triangle budget".into());
                }
                for &ix in &mesh.indices[tri * 3..tri * 3 + 3] {
                    let u = ix as usize;
                    let source = ((*sector as u64) << 32) | u64::from(ix);
                    // Sector vertex colours are blend data for the shader, not a tint.
                    let i = geometry.push_vertex(source, mesh.positions[u], mesh.normals[u],
                        mesh.uv0[u], mesh.uv1[u], [1.0; 4]);
                    geometry.indices.push(i);
                }
                triangles += 1;
            }
        }
    }

    let parts: Vec<_> = by_material.into_iter()
        .filter(|(_, g)| !g.indices.is_empty())
        .map(|((pass, material), g)| {
            let record = set.and_then(|s| s.passes.get(pass))
                .and_then(|p| p.materials.get(material));
            let texture = |tex: Option<u16>| {
                let tex = tex.filter(|&t| t != 0xFFFF)?;
                set?.textures.get(tex as usize).filter(|t| !t.is_empty()).cloned()
            };
            let mut desc = PartMaterial::plain(texture(record.map(|r| r.color_tex)),
                texture(record.map(|r| r.normal_tex)));
            // Decal kind 5 uses alpha blending; retain the visible sector colors.
            if record.is_some_and(|r| r.kind == 5) {
                desc.blend = PropBlend::Alpha;
            }
            (g, desc)
        }).collect();
    if parts.is_empty() {
        return Err("I3 contains no visible sector geometry".into());
    }
    Ok(parts)
}

/// Name of a model in the caches; the look of a Godot scene can change while the editor runs.
fn model_key(path: &str) -> String {
    if crate::godot_project::is_scene(path) { crate::godot_project::look_key(path) } else { virtual_key(path) }
}

/// Whether `path` can be placed: a model of the client or a scene of the Godot project.
pub fn known_model(index: &AssetIndex, path: &str) -> bool {
    if crate::godot_project::is_scene(path) { return crate::godot_project::scene(path).is_some(); }
    [".m3", ".i3"].iter().any(|e| path.to_ascii_lowercase().ends_with(e)) && index.resolve(path).is_some()
}

fn model_kind(path: &str) -> Option<ModelKind> {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".m3") {
        Some(ModelKind::M3)
    } else if lower.ends_with(".i3") || lower.ends_with(".dgn") {
        Some(ModelKind::I3)
    } else {
        None
    }
}

impl PropModelCache {
    /// Whether this path has already been decoded successfully or failed permanently.
    /// Deferred roots use this to avoid retrying missing/corrupt models every frame.
    fn model_is_cached(&self, path: &str) -> bool {
        let key = model_key(path);
        self.models.lock().is_ok_and(|models| models.contains_key(&key))
    }

    pub(crate) fn texture(&self, index: &AssetIndex, images: &mut Assets<Image>, path: &str) -> Option<Handle<Image>> {
        let key = virtual_key(path);
        let mut map = self.textures.lock().ok()?;
        if let Some(hit) = map.get(&key) {
            return hit.clone();
        }
        let handle = read_asset(index, path)
            .and_then(|data| model_texture(&data))
            .map(|image| images.add(image));
        map.insert(key, handle.clone());
        handle
    }

    fn normal_map(&self, index: &AssetIndex, images: &mut Assets<Image>, path: &str, kind: ModelKind) -> Option<Handle<Image>> {
        let key = (virtual_key(path), kind == ModelKind::M3);
        let mut map = self.normal_maps.lock().ok()?;
        if let Some(hit) = map.get(&key) {
            return hit.clone();
        }
        let handle = read_asset(index, path)
            .and_then(|data| model_texture_impl(&data, Some(kind), false))
            .map(|image| images.add(image));
        map.insert(key, handle.clone());
        handle
    }

    pub(crate) fn load(
        &self,
        index: &AssetIndex,
        meshes: &mut Assets<Mesh>,
        materials: &mut Assets<StandardMaterial>,
        layered_materials: &mut Assets<M3LayerMaterial>,
        images: &mut Assets<Image>,
        path: &str,
        budget: &mut usize,
    ) -> Option<CachedModel> {
        let scene = crate::godot_project::is_scene(path);
        let kind = if scene { ModelKind::M3 } else { model_kind(path)? };
        let key = model_key(path);
        if let Some(hit) = self.models.lock().ok()?.get(&key) {
            return hit.clone();
        }
        if *budget == 0 || scene && crate::godot_project::awaited(path) {
            return None;
        }
        *budget -= 1;
        if scene {
            let entry = crate::godot_project::look(path).and_then(|data| {
                crate::glb::load(&data, meshes, materials, images)
                    .map_err(|error| warn!("{path}: {error}")).ok()
            }).or_else(|| Some(crate::glb::marker(meshes, materials)));
            self.models.lock().ok()?.insert(key, entry.clone());
            return entry;
        }
        // An M3 with a moving idle clip is kept around for CPU skinning.
        let mut animated = None;
        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            read_asset(index, path).and_then(|data| match kind {
                ModelKind::M3 => {
                    let model = m3::read_m3(&data).ok()?;
                    let clip = crate::prop_anim::stand_clip(&model);
                    let parts = m3_model_geometry(&model, clip.is_some()).ok()?.into_iter()
                        .map(|(geometry, material)| (geometry, m3_part_material(&model, material)))
                        .collect();
                    animated = clip.map(|clip| (std::sync::Arc::new(model), clip));
                    Some(parts)
                }
                // A dungeon definition is drawn as the structure it names.
                ModelKind::I3 if data.starts_with(b"NGND") => {
                    let model = wildstar_formats::dgn::read_definition(&data).ok()?.model;
                    i3_geometry(index, &model, &read_asset(index, &model)?).ok()
                }
                ModelKind::I3 => i3_geometry(index, path, &data).ok(),
            })
        })).ok().flatten();
        let entry = built.map(|parts: Vec<(PartGeometry, PartMaterial)>| CachedModel {
            parts: parts
                .into_iter()
                .map(|(mut geometry, desc)| {
                    let animation = animated.as_ref().map(|(model, (start_ms, end_ms))| {
                        std::sync::Arc::new(crate::prop_anim::PartAnimation {
                            model: model.clone(), start_ms: *start_ms, end_ms: *end_ms,
                            sources: std::mem::take(&mut geometry.skin_sources),
                        })
                    });
                    let color = desc.color.as_deref().and_then(|t| self.texture(index, images, t));
                    let normal = desc.normal.as_deref().and_then(|t| self.normal_map(index, images, t, kind));
                    let mut mesh = geometry.into_mesh();
                    let repeated_pair = desc.overlays.len() == 3
                        && desc.color == desc.overlays[1].colour
                        && desc.overlays[0].colour == desc.overlays[2].colour;
                    let extra: Vec<_> = desc.overlays.iter().take(3).enumerate().map(|(slot, layer)| {
                        crate::m3_layers::LayerTextures {
                            colour: layer.colour.as_deref().and_then(|t| self.texture(index, images, t)),
                            normal: layer.normal.as_deref().and_then(|t| self.normal_map(index, images, t, kind)),
                            opacity: layer.opacity,
                            tint: layer.color_mod,
                            secondary_uv: slot == 0 || (slot == 2 && repeated_pair),
                        }
                    }).collect();
                    if (normal.is_some() || extra.iter().any(|layer| layer.normal.is_some()))
                        && !mesh.contains_attribute(Mesh::ATTRIBUTE_TANGENT)
                    {
                        generate_fast_tangents(&mut mesh);
                    }
                    let base = standard_material(kind, &desc, color, normal);
                    let layered = if kind == ModelKind::M3 {
                        extension_for(
                            base.base_color_texture.as_ref(), &extra, desc.blend == PropBlend::Cutout,
                        ).map(|extension| {
                            layered_materials.add(ExtendedMaterial {
                                base: base.clone(), extension,
                            })
                        })
                    } else { None };
                    ModelPart {
                        mesh: meshes.add(mesh),
                        material: materials.add(base),
                        layered,
                        animation,
                    }
                })
                .collect(),
        });
        self.models.lock().ok()?.insert(key, entry.clone());
        entry
    }

    /// Human readable metadata of a model; every referenced path is checked against the client index.
    pub fn report(&self, index: &AssetIndex, path: &str) -> Vec<String> {
        if crate::godot_project::is_scene(path) { return crate::godot_project::report(path); }
        let key = virtual_key(path);
        if let Some(hit) = self.reports.lock().ok().and_then(|r| r.get(&key).cloned()) {
            return hit;
        }
        let lines = build_report(index, path);
        if let Ok(mut reports) = self.reports.lock() {
            reports.insert(key, lines.clone());
        }
        lines
    }
}

fn found(index: &AssetIndex, path: &str) -> &'static str {
    if index.resolve(path).is_some() { "OK" } else { "MISSING" }
}

fn build_report(index: &AssetIndex, path: &str) -> Vec<String> {
    let mut out = vec![format!("File: {} [{}]", path, found(index, path))];
    let Some(kind) = model_kind(path) else {
        out.push("Not an .m3/.i3 model".into());
        return out;
    };
    let Some(file) = index.resolve(path) else { return out };
    if std::fs::metadata(&file.path).is_ok_and(|m| m.len() > MAX_MODEL_BYTES) {
        out.push("Asset too large for interactive preview (64 MiB limit)".into());
        return out;
    }
    let Ok(data) = std::fs::read(&file.path) else {
        out.push("Cannot read file".into());
        return out;
    };
    match kind {
        ModelKind::M3 => match m3::read_m3(&data) {
            Ok(m) => {
                out.push(format!("M3: {} vertices, {} triangles, {} meshes ({} hidden)",
                    m.vertices.len(), m.triangle_count(), m.meshes.len(),
                    m.meshes.iter().filter(|x| x.is_hidden()).count()));
                out.push(format!("Bounds: {:?} .. {:?}", m.bounds_min, m.bounds_max));
                out.push(format!("Bones: {}, clips: {}, materials: {}", m.bones.len(), m.clips.len(), m.materials.len()));
                out.push(format!("Visible meshes: {} | skinned vertices: {}",
                    m.meshes.iter().filter(|mesh| mesh.is_visible_default(&m.mesh_display)).count(),
                    m.vertices.iter().filter(|v| v.bone_weight.iter().skip(1).any(|&w| w > 0)).count()));
                for (i, mat) in m.materials.iter().enumerate().take(64) {
                    out.push(format!("Material {i}: {:?}, {} layers | opacity {:.2}, gloss {:.2}, glow {:.2}, color {:?}",
                        mat.blend, mat.layer_count, mat.opacity, mat.gloss, mat.glow, mat.color_mod));
                    for (layer_index, layer) in mat.layers.iter().enumerate() {
                        let path = layer.color_texture.and_then(|idx| m.textures.get(idx));
                        out.push(format!("  Layer {layer_index}: color={} [{}], normal={:?}, class={}, type={}, modes={:?}, opacity={:.2}",
                            path.map(|t|t.name.as_str()).unwrap_or("<none>"),
                            path.map(|t|found(index,&t.name)).unwrap_or("none"),
                            layer.normal_texture, layer.class, layer.type_id, layer.modes, layer.opacity));
                    }
                }
                for (i, mesh) in m.meshes.iter().enumerate().take(64) {
                    out.push(format!("Mesh {i}: {} triangles | material {} | group {} | {}",
                        mesh.index_count / 3, mesh.material, mesh.group,
                        if mesh.is_visible_default(&m.mesh_display) { "visible" } else { "hidden" }));
                }
                for (i, clip) in m.clips.iter().enumerate().take(40) {
                    out.push(format!("Clip {i}: animation {} variant {} | {}..{} ms",
                        clip.anim_id, clip.variant, clip.start_ms, clip.end_ms));
                }
                for (i, t) in m.textures.iter().enumerate() {
                    let kind = match t.kind { 0 => "color", 1 => "normal", 2 => "skinfx", _ => "?" };
                    out.push(format!("Texture {i} ({kind}): {} [{}]", t.name, found(index, &t.name)));
                }
            }
            Err(e) => out.push(format!("M3 read error: {e}")),
        },
        ModelKind::I3 => match i3::read_model(&data) {
            Ok(m) => {
                out.push(format!("I3 bounds: {:?} .. {:?}", m.bbox_min, m.bbox_max));
                out.push(format!("Portals: {}", m.portals.len()));
                for (i, name) in m.sectors.iter().enumerate() {
                    let sector = m.sector_path(path, i).unwrap_or_default();
                    let detail = read_asset(index, &sector)
                        .and_then(|bytes| i3::read_sector(&bytes).ok())
                        .map(|mesh| format!("{} verts, {} tris, {} submeshes",
                            mesh.positions.len(), mesh.triangle_count(), mesh.submeshes.len()))
                        .unwrap_or_else(|| "not decoded".into());
                    out.push(format!("Sector {i} '{name}' ({}): {} [{}] | {}",
                        if m.sector_exterior[i] { "exterior" } else { "interior" }, sector, found(index, &sector), detail));
                }
                for set in &m.sets {
                    out.push(format!("Material set '{}': {} textures, {} passes", set.name, set.textures.len(), set.passes.len()));
                    for t in set.textures.iter().filter(|t| !t.is_empty()) {
                        out.push(format!("  {t} [{}]", found(index, t)));
                    }
                }
            }
            Err(e) => {
                // A FEDS sector opened directly.
                match i3::read_sector(&data) {
                    Ok(s) => out.push(format!("I3 sector '{}': {} vertices, {} triangles, {} submeshes ({} collision-only), UV1 + vertex colours available",
                        s.name, s.positions.len(), s.triangle_count(), s.submeshes.len(),
                        s.submeshes.iter().filter(|sub| sub.is_collision_only()).count())),
                    Err(_) => out.push(format!("I3 read error: {e}")),
                }
            }
        },
    }
    out
}

fn bounds_of(kind: ModelKind, data: &[u8]) -> Result<([f32; 3], [f32; 3]), String> {
    Ok(match kind {
        ModelKind::M3 => {
            let m = m3::read_m3(data)?;
            (m.bounds_min, m.bounds_max)
        }
        ModelKind::I3 => {
            if i3::is_sector(data) {
                let m = i3::read_sector(data)?;
                (m.bbox_min, m.bbox_max)
            } else {
                let m = i3::read_model(data)?;
                (m.bbox_min, m.bbox_max)
            }
        }
    })
}

/// Lowest and highest corner of a model at scale 1.
pub fn model_bounds(index: &AssetIndex, path: &str) -> Result<([f32; 3], [f32; 3]), String> {
    if crate::godot_project::is_scene(path) {
        let scene = crate::godot_project::scene(path).ok_or("Not in the Godot project")?;
        // The marker of a scene without a model.
        if scene.file.is_empty() { return Ok(([-0.25, 0.0, -0.25], [0.25, 0.5, 0.25])); }
        return Ok((scene.low, scene.high));
    }
    let kind = model_kind(path).ok_or("Not a .m3 or .i3 model")?;
    bounds_of(kind, &read_asset(index, path).ok_or("Model not found")?)
}

/// Entity hierarchy and bounds of a standalone prop preview.
/// The root is centered on the model bounds so orbiting the model stays in place.
pub struct PreviewScene {
    pub entities: Vec<Entity>,
    pub root: Entity,
    pub parts: Vec<Entity>,
    pub min: [f32; 3],
    pub max: [f32; 3],
}

/// Open one indexed model as an independent ParaWorld viewport preview.
/// All files are read-only; the FEDI sector companions still resolve through ClientData.
pub fn spawn_model_preview(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    layered_materials: &mut Assets<M3LayerMaterial>,
    images: &mut Assets<Image>,
    index: &AssetIndex,
    cache: &PropModelCache,
    path: &str,
) -> Result<PreviewScene, String> {
    let (min, max) = model_bounds(index, path)?;
    let mut budget = 1;
    let model = cache.load(index, meshes, materials, layered_materials, images, path, &mut budget)
        .ok_or("Model has no drawable parts (or sector files could not be loaded)")?;
    let center = (Vec3::from_array(min) + Vec3::from_array(max)) * 0.5;
    let root = commands.spawn((Transform::from_translation(center), Visibility::default())).id();
    // Only store `root` in `entities` because Bevy's `despawn()` recursively despawns children.
    let entities = vec![root];
    let mut parts = Vec::new();
    for part in &model.parts {
        let child = if let Some(layered) = &part.layered {
            commands.spawn((Mesh3d(part.mesh.clone()), MeshMaterial3d(layered.clone()),
                Transform::from_translation(-center))).id()
        } else {
            commands.spawn((Mesh3d(part.mesh.clone()), MeshMaterial3d(part.material.clone()),
                Transform::from_translation(-center))).id()
        };
        if let Some(animation) = &part.animation {
            commands.entity(child).insert(crate::prop_anim::AnimatedPart(animation.clone()));
        }
        commands.entity(root).add_child(child);
        parts.push(child);
    }
    Ok(PreviewScene { entities, root, parts, min, max })
}

fn attach_model_parts(commands:&mut Commands,root:Entity,model:&CachedModel){
    for part in &model.parts {
        let child = if let Some(layered) = &part.layered {
            commands.spawn((Mesh3d(part.mesh.clone()), MeshMaterial3d(layered.clone()),
                Transform::default())).id()
        } else {
            commands.spawn((Mesh3d(part.mesh.clone()), MeshMaterial3d(part.material.clone()),
                Transform::default())).id()
        };
        if let Some(animation) = &part.animation {
            commands.entity(child).insert(crate::prop_anim::AnimatedPart(animation.clone()));
        }
        commands.entity(root).add_child(child);
    }
}

/// Decoration of placed dungeons: the first dressing of each `.dgn`, moved into world space.
/// Which dressing a placement really selects is not decoded yet.
fn dressing_props(index: &AssetIndex, props: &[AreaProp]) -> Vec<AreaProp> {
    let mut out = Vec::new();
    // Diagnostics: look at the bare structures.
    if std::env::var_os("PARAWORLD_NO_DRESSING").is_some() { return out; }
    for prop in props {
        let Some(path) = prop.model_path.as_deref() else { continue };
        if !path.to_ascii_lowercase().ends_with(".dgn") { continue }
        let Some(definition) = read_asset(index, path)
            .and_then(|data| wildstar_formats::dgn::read_definition(&data).ok()) else { continue };
        let Some(dressing) = definition.dressings.first() else { continue };
        // Dressing paths are stored in full or relative to the definition's folder.
        let folder = path.rfind(['\\', '/']).map_or("", |end| &path[..=end]);
        let Some(placements) = read_asset(index, dressing)
            .or_else(|| read_asset(index, &format!("{folder}{dressing}")))
            .and_then(|data| wildstar_formats::dgn::read_dressing(&data).ok()) else {
            warn!("dressing {dressing} of {path} cannot be read");
            continue;
        };
        let origin = Vec3::from_array(prop.position_xyz);
        let turn = Quat::from_array(prop.rotation_xyzw);
        let turn = if turn.length_squared() > 1e-4 { turn.normalize() } else { Quat::IDENTITY };
        for placement in placements.into_iter().take(2000) {
            let position = origin + turn * (Vec3::from_array(placement.position) * prop.scale);
            let rotation = turn * Quat::from_array(placement.rotation_xyzw);
            out.push(AreaProp {
                index: prop.index,
                model_path: Some(placement.model),
                scale: placement.scale * prop.scale,
                rotation_xyzw: rotation.to_array(),
                position_xyz: position.to_array(),
                tint: 0,
                name_offset: 0,
                raw_record: [0; 104], extra: Vec::new(),
            });
        }
    }
    out
}

pub fn spawn_props(
    commands: &mut Commands,
    props: &[AreaProp],
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
    layered_materials: &mut Assets<M3LayerMaterial>,
    images: &mut Assets<Image>,
    index: Option<&AssetIndex>,
    cache: &PropModelCache,
) -> Vec<Entity> {
    if props.is_empty() {
        return Vec::new();
    }

    // Tile integration never performs new disk reads or model/texture decodes.
    // Cached models appear immediately; all others are resolved one per frame.
    let mut budget = 0;
    let mut entities = Vec::with_capacity(props.len().min(1000));
    let dressed = index.map(|index| dressing_props(index, props)).unwrap_or_default();
    let none = AssetIndex::default();
    let bare = std::env::var_os("PARAWORLD_NO_DRESSING").is_some();
    let shown = props.iter().take(3000).chain(&dressed)
        .filter(|prop| !bare || !prop.model_path.as_deref()
            .is_some_and(|path| path.to_ascii_lowercase().ends_with(".m3")));
    for prop in shown {
        let pos = Vec3::new(prop.position_xyz[0], prop.position_xyz[1], prop.position_xyz[2]);
        let q = prop.rotation_xyzw;
        let len_sq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
        let rot = if len_sq > 0.0001 {
            Quat::from_xyzw(q[0], q[1], q[2], q[3]).normalize()
        } else {
            Quat::IDENTITY
        };
        let scale = Vec3::splat(prop.scale.clamp(0.05, 100.0));
        let transform = Transform { translation: pos, rotation: rot, scale };
        let marker = PropMarker { index: prop.index, model_path: prop.model_path.clone() };
        let tint = crate::prop_tint::PropTint(prop.tint);

        // Scenes of a Godot project need no game client.
        let index = index.or(prop.model_path.as_deref().is_some_and(crate::godot_project::is_scene).then_some(&none));
        let model = index
            .zip(prop.model_path.as_deref())
            .and_then(|(index, path)| cache.load(index, meshes, materials, layered_materials, images, path, &mut budget));
        let atmospheric = prop.model_path.as_deref().is_some_and(is_atmospheric_card);
        // Only store parent roots: Bevy recursively despawns their mesh children.
        match model {
            Some(model) => {
                let root = commands.spawn((transform, Visibility::Inherited, marker, tint)).id();
                entities.push(root);
                attach_model_parts(commands,root,&model);
            }
            None => {
                let entity = commands.spawn((transform, Visibility::Hidden, marker, tint)).id();
                entities.push(entity);
                let deferred=index.zip(prop.model_path.as_deref()).is_some_and(|(_,path)|
                    (model_kind(path).is_some()||crate::godot_project::is_scene(path))&&!cache.model_is_cached(path));
                if deferred{commands.entity(entity).insert(PendingPropModel);}
            }
        }
        if atmospheric {
            if let Some(&root) = entities.last() {
                commands.entity(root).insert(AtmosphericCard);
            }
        }
    }
    entities
}

/// Resolve hidden prop roots without monopolizing the render thread. A single
/// frame may attach any number of already cached instances, but decodes at most
/// one new model. Active terrain strokes take priority over asset streaming.
pub fn resolve_deferred_props(
    mut commands:Commands,
    client:Res<crate::client_data::ClientFiles>,
    edit:Res<crate::terrain_edit::TerrainEdit>,
    paint:Res<crate::terrain_paint::TerrainPaint>,
    clutter_paint:Res<crate::clutter_paint::ClutterPaint>,
    mut meshes:ResMut<Assets<Mesh>>,
    mut materials:ResMut<Assets<StandardMaterial>>,
    mut layered_materials:ResMut<Assets<M3LayerMaterial>>,
    mut images:ResMut<Assets<Image>>,
    mut pending:Query<(Entity,&PropMarker,&mut Visibility),With<PendingPropModel>>,
){
    if edit.stroking()||paint.stroking()||clutter_paint.stroking(){return;}
    let none=AssetIndex::default();
    let index=client.index.as_deref().unwrap_or(&none);
    let mut budget=MODEL_LOADS_PER_FRAME;
    for (entity,marker,mut visibility) in pending.iter_mut(){
        let Some(path)=marker.model_path.as_deref() else{
            commands.entity(entity).remove::<PendingPropModel>();
            continue;
        };
        let scene=crate::godot_project::is_scene(path);
        if client.index.is_none()&&!scene{continue;}
        if scene&&crate::godot_project::awaited(path){continue;}
        if budget==0&&!client.prop_models.model_is_cached(path){break;}
        let model=client.prop_models.load(index,&mut meshes,&mut materials,
            &mut layered_materials,&mut images,path,&mut budget);
        // Both success and a cached parse failure complete this queue entry;
        // corrupt/missing models therefore cannot cause a retry every frame.
        commands.entity(entity).remove::<PendingPropModel>();
        if let Some(model)=model{
            attach_model_parts(&mut commands,entity,&model);
            *visibility=Visibility::Inherited;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_fade_ignores_duplicate_windings_and_keeps_interior_coverage() {
        let mut geometry = PartGeometry {
            indices: vec![
                0, 1, 4, 1, 2, 4, 2, 3, 4, 3, 0, 4,
                4, 1, 0, 4, 2, 1, 4, 3, 2, 4, 0, 3,
            ],
            colors: vec![[1.0; 4]; 5],
            ..default()
        };
        geometry.fade_open_edges();
        assert!(geometry.colors[..4].iter().all(|color| color[3] == 0.0));
        assert_eq!(geometry.colors[4], [1.0; 4]);
    }

    #[test]
    fn model_texture_uploads_authored_mips_in_gpu_order() {
        let mut tex = vec![0; 112];
        tex[..4].copy_from_slice(b"\0GFX");
        tex[4] = 3;
        tex[8] = 2;
        tex[12] = 2;
        tex[24] = 2;
        tex.extend([3, 2, 1, 63]);
        tex.extend([6, 5, 4, 255].repeat(4));

        let image = model_texture(&tex).unwrap();
        assert_eq!(image.texture_descriptor.mip_level_count, 2);
        let pixels = image.data.unwrap();
        assert_eq!(pixels[..16], [4, 5, 6, 255].repeat(4));
        assert_eq!(pixels[16..], [1, 2, 3, 63]);
    }
}
