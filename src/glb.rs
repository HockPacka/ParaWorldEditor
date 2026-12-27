//! Models of a Godot project, read from the GLB looks of `godot_project`.
use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, Face, TextureDimension, TextureFormat};

use crate::props::{CachedModel, ModelPart, PartGeometry, generate_fast_tangents, repeat_sampler};

/// Texture with smaller levels, so that distant objects do not flicker.
fn texture(bytes: &[u8], srgb: bool) -> Option<Image> {
    let mut level = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = level.dimensions();
    let format = if srgb { TextureFormat::Rgba8UnormSrgb } else { TextureFormat::Rgba8Unorm };
    let mut image = Image::new_uninit(Extent3d { width, height, depth_or_array_layers: 1 },
        TextureDimension::D2, format, RenderAssetUsages::default());
    let mut pixels = level.as_raw().clone();
    let mut levels = 1;
    while level.width() > 1 || level.height() > 1 {
        level = image::imageops::resize(&level, (level.width() / 2).max(1), (level.height() / 2).max(1),
            image::imageops::FilterType::Triangle);
        pixels.extend_from_slice(level.as_raw());
        levels += 1;
    }
    image.data = Some(pixels);
    image.texture_descriptor.mip_level_count = levels;
    image.sampler = repeat_sampler();
    Some(image)
}

fn image_bytes<'a>(texture: &gltf::Texture<'a>, blob: &'a [u8]) -> Option<&'a [u8]> {
    match texture.source().source() {
        gltf::image::Source::View { view, .. } => blob.get(view.offset()..view.offset() + view.length()),
        gltf::image::Source::Uri { .. } => None,
    }
}

/// One geometry per material, placed as the nodes say.
fn geometry(file: &gltf::Gltf, blob: &[u8]) -> Vec<(Option<usize>, PartGeometry)> {
    let mut parts: Vec<(Option<usize>, PartGeometry)> = Vec::new();
    let mut open: Vec<(gltf::Node, Mat4)> = file.scenes().flat_map(|s| s.nodes()).map(|n| (n, Mat4::IDENTITY)).collect();
    let mut number = 0u64;
    while let Some((node, parent)) = open.pop() {
        let at = parent * Mat4::from_cols_array_2d(&node.transform().matrix());
        open.extend(node.children().map(|c| (c, at)));
        let Some(mesh) = node.mesh() else { continue };
        let turn = Mat3::from_mat4(at);
        let mirrored = turn.determinant() < 0.0;
        let normals_by = if turn.determinant().abs() > 1e-12 { turn.inverse().transpose() } else { turn };
        for primitive in mesh.primitives().filter(|p| p.mode() == gltf::mesh::Mode::Triangles) {
            let reader = primitive.reader(|buffer| (buffer.index() == 0).then_some(blob));
            let Some(positions) = reader.read_positions() else { continue };
            let positions: Vec<[f32; 3]> = positions.collect();
            let normals: Vec<[f32; 3]> = reader.read_normals().map(|n| n.collect()).unwrap_or_default();
            let uvs: Vec<[f32; 2]> = reader.read_tex_coords(0).map(|u| u.into_f32().collect()).unwrap_or_default();
            let colors: Vec<[f32; 4]> = reader.read_colors(0).map(|c| c.into_rgba_f32().collect()).unwrap_or_default();
            let mut indices: Vec<u32> = match reader.read_indices() {
                Some(indices) => indices.into_u32().collect(),
                None => (0..positions.len() as u32).collect(),
            };
            indices.truncate(indices.len() / 3 * 3);
            if mirrored { indices.chunks_exact_mut(3).for_each(|t| t.swap(1, 2)); }
            let material = primitive.material().index();
            let slot = parts.iter().position(|p| p.0 == material).unwrap_or_else(|| {
                parts.push((material, PartGeometry::default()));
                parts.len() - 1
            });
            let part = &mut parts[slot].1;
            for index in indices {
                let i = index as usize;
                let Some(position) = positions.get(i) else { continue };
                let normal = normals.get(i).copied().map_or(Vec3::Y, Vec3::from_array);
                let uv = uvs.get(i).copied().unwrap_or_default();
                let new = part.push_vertex(number << 32 | u64::from(index), at.transform_point3(Vec3::from_array(*position)).to_array(),
                    (normals_by * normal).normalize_or(Vec3::Y).to_array(), uv, uv, colors.get(i).copied().unwrap_or([1.0; 4]));
                part.indices.push(new);
            }
            number += 1;
        }
    }
    parts.retain(|p| !p.1.indices.is_empty());
    parts
}

pub fn load(bytes: &[u8], meshes: &mut Assets<Mesh>, materials: &mut Assets<StandardMaterial>, images: &mut Assets<Image>)
    -> Result<CachedModel, String> {
    let file = gltf::Gltf::from_slice(bytes).map_err(|e| e.to_string())?;
    let blob = file.blob.as_deref().ok_or("GLB without data")?;
    let mut pictures: HashMap<(usize, bool), Option<Handle<Image>>> = HashMap::new();
    let mut picture = |texture_: gltf::Texture, srgb: bool| pictures.entry((texture_.source().index(), srgb))
        .or_insert_with(|| image_bytes(&texture_, blob).and_then(|b| texture(b, srgb)).map(|i| images.add(i))).clone();
    let parts: Vec<ModelPart> = geometry(&file, blob).into_iter().map(|(index, geometry)| {
        let mut mesh = geometry.into_mesh();
        let mut made = StandardMaterial { perceptual_roughness: 0.9, base_color: Color::srgb(0.7, 0.7, 0.7), ..default() };
        if let Some(material) = index.and_then(|i| file.materials().nth(i)) {
            let look = material.pbr_metallic_roughness();
            let [r, g, b, a] = look.base_color_factor();
            made.base_color = Color::linear_rgba(r, g, b, a);
            made.metallic = look.metallic_factor();
            made.perceptual_roughness = look.roughness_factor().max(0.089);
            if let Some(info) = look.base_color_texture() {
                if let Some(t) = info.texture_transform() {
                    made.uv_transform = bevy::math::Affine2::from_scale_angle_translation(
                        t.scale().into(), -t.rotation(), t.offset().into());
                }
                made.base_color_texture = picture(info.texture(), true);
            }
            if let Some(info) = material.normal_texture() {
                made.normal_map_texture = picture(info.texture(), false);
                if made.normal_map_texture.is_some() { generate_fast_tangents(&mut mesh); }
            }
            let glow = material.emissive_factor();
            made.emissive = LinearRgba::rgb(glow[0], glow[1], glow[2]);
            made.alpha_mode = match material.alpha_mode() {
                gltf::material::AlphaMode::Opaque => AlphaMode::Opaque,
                gltf::material::AlphaMode::Mask => AlphaMode::Mask(material.alpha_cutoff().unwrap_or(0.5)),
                gltf::material::AlphaMode::Blend => AlphaMode::Blend,
            };
            made.double_sided = material.double_sided();
            made.cull_mode = (!material.double_sided()).then_some(Face::Back);
            made.unlit = material.unlit();
        }
        ModelPart { mesh: meshes.add(mesh), material: materials.add(made), layered: None, animation: None }
    }).collect();
    if parts.is_empty() { return Err("GLB without triangles".into()); }
    Ok(CachedModel { parts })
}

/// Stands for a scene with nothing to see in the editor: an effect, a light, or one that is missing.
pub fn marker(meshes: &mut Assets<Mesh>, materials: &mut Assets<StandardMaterial>) -> CachedModel {
    let mesh = Mesh::from(Cuboid::new(0.5, 0.5, 0.5)).translated_by(Vec3::Y * 0.25);
    let colour = Color::srgb(1.0, 0.45, 0.1);
    let material = StandardMaterial { base_color: colour, emissive: colour.to_linear() * 0.4, ..default() };
    CachedModel { parts: vec![ModelPart { mesh: meshes.add(mesh), material: materials.add(material), layered: None, animation: None }] }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A GLB of one triangle, mirrored and moved by its node.
    fn triangle() -> Vec<u8> {
        let mut data: Vec<u8> = Vec::new();
        for v in [[0f32, 0., 0.], [1., 0., 0.], [0., 1., 0.]].iter().flatten() { data.extend(v.to_le_bytes()); }
        let mut json = br#"{"asset":{"version":"2.0"},"scene":0,"scenes":[{"nodes":[0]}],
            "nodes":[{"mesh":0,"scale":[-1,1,1],"translation":[5,0,0]}],
            "meshes":[{"primitives":[{"attributes":{"POSITION":0},"material":0}]}],
            "materials":[{"doubleSided":true,"alphaMode":"MASK","pbrMetallicRoughness":{"baseColorFactor":[1,0,0,1]}}],
            "accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}],
            "bufferViews":[{"buffer":0,"byteLength":36}],"buffers":[{"byteLength":36}]}"#.to_vec();
        while json.len() % 4 != 0 { json.push(b' '); }
        let mut out = b"glTF".to_vec();
        for n in [2, (12 + 8 + json.len() + 8 + data.len()) as u32, json.len() as u32, 0x4E4F534A] { out.extend(n.to_le_bytes()); }
        out.extend(&json);
        for n in [data.len() as u32, 0x004E4942] { out.extend(n.to_le_bytes()); }
        out.extend(&data);
        out
    }

    #[test]
    fn nodes_place_and_mirror_the_triangles() {
        let file = gltf::Gltf::from_slice(&triangle()).unwrap();
        let parts = geometry(&file, file.blob.as_deref().unwrap());
        assert_eq!(parts.len(), 1);
        // The second and third corner change places so that the front stays the front.
        assert_eq!(parts[0].1.positions, [[5., 0., 0.], [5., 1., 0.], [4., 0., 0.]]);

        let (mut meshes, mut materials, mut images) = (Assets::default(), Assets::<StandardMaterial>::default(), Assets::default());
        let model = load(&triangle(), &mut meshes, &mut materials, &mut images).unwrap();
        let material = materials.get(&model.parts[0].material).unwrap();
        assert!(material.double_sided && material.alpha_mode == AlphaMode::Mask(0.5));
        assert_eq!(material.base_color.to_linear().red, 1.0);
    }
}
