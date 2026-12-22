//! Camera-relative WildStar CloudSet fields with native M3Cloud shading.
//! Geometry and UNORM control textures are shared; one new model is decoded per frame.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use bevy::asset::{embedded_asset, RenderAssetUsages};
use bevy::camera::visibility::NoFrustumCulling;
use bevy::light::NotShadowCaster;
use bevy::mesh::{Indices, MeshVertexBufferLayoutRef};
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, CompareFunction, PrimitiveTopology, RenderPipelineDescriptor, ShaderType,
    SpecializedMeshPipelineError,
};
use bevy::shader::ShaderRef;
use wildstar_formats::assets::{virtual_key, AssetIndex};
use wildstar_formats::m3;
use wildstar_formats::sky_cloud::{
    build_sky_clouds, sky_cloud_sets, sky_track_cloud_sets, SkyCloud, SkyCloudSet,
    SkyTrackCloudSet,
};
use wildstar_formats::tbl::Table;

use crate::sky::{EvaluatedSky, SkyManager};
use crate::sky_dome::SkyGradient;
use crate::m3_skin;

pub(super) struct SkyCloudPlugin;

impl Plugin for SkyCloudPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "sky_cloud.wesl");
        app.init_resource::<CloudField>()
            .add_plugins(MaterialPlugin::<CloudMaterial>::default());
    }
}

#[derive(Clone, Debug, Default, PartialEq, ShaderType)]
struct CloudParams {
    gradient: SkyGradient,
    sun_direction: Vec4,
    sun_color: Vec4,
    tint: Vec4,
    fog: Vec4,
}

#[derive(Asset, AsBindGroup, Clone, Debug, TypePath)]
pub(super) struct CloudMaterial {
    #[texture(0)]
    #[sampler(1)]
    texture: Handle<Image>,
    #[uniform(2)]
    params: CloudParams,
}

impl Material for CloudMaterial {
    fn vertex_shader() -> ShaderRef {
        "embedded://ParaWorldEditor/sky_cloud.wesl".into()
    }

    fn fragment_shader() -> ShaderRef {
        Self::vertex_shader()
    }

    fn alpha_mode(&self) -> AlphaMode {
        // Native Gx blending mode 2 is SRC_ALPHA / INV_SRC_ALPHA.
        AlphaMode::Blend
    }

    fn depth_bias(&self) -> f32 {
        // Keep the cloud field behind scene transparency and above the SKY models.
        -100_000.0
    }

    fn enable_prepass() -> bool {
        false
    }

    fn enable_shadows() -> bool {
        false
    }

    fn specialize(
        _pipeline: &MaterialPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        layout: &MeshVertexBufferLayoutRef,
        _key: MaterialPipelineKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        descriptor.vertex.buffers = vec![layout.0.get_layout(&[
            Mesh::ATTRIBUTE_POSITION.at_shader_location(0),
            Mesh::ATTRIBUTE_UV_0.at_shader_location(1),
        ])?];
        descriptor.primitive.cull_mode = None;
        if let Some(depth) = &mut descriptor.depth_stencil {
            depth.depth_compare = Some(CompareFunction::GreaterEqual);
            depth.depth_write_enabled = Some(false);
        }
        Ok(())
    }
}

struct CloudPart {
    mesh: Handle<Mesh>,
    texture: Handle<Image>,
    tint: Vec4,
    dedicated_cloud: bool,
    skin_sources: Vec<(u32, u16)>,
}

struct CloudModel {
    parts: Vec<CloudPart>,
    animation: Option<CloudAnimation>,
}

struct CloudAnimation {
    model: m3::M3Model,
    start_ms: u32,
    duration_ms: u32,
}

impl CloudModel {
    fn animate(&self, elapsed_ms: u64, meshes: &mut Assets<Mesh>) {
        let Some(animation) = &self.animation else { return };
        let offset = (elapsed_ms % u64::from(animation.duration_ms)) as u32;
        let pose = m3_skin::skin_matrices(&animation.model, animation.start_ms + offset);
        for part in &self.parts {
            if let Some(mut mesh) = meshes.get_mut(&part.mesh) {
                mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION,
                    m3_skin::skin_positions(&animation.model, &pose, &part.skin_sources));
            }
        }
    }
}

struct CloudInstance {
    entity: Entity,
    path: String,
    model: Option<Arc<CloudModel>>,
    materials: Vec<Handle<CloudMaterial>>,
}

#[derive(Component)]
pub(crate) struct CloudRoot;

#[derive(Resource, Default)]
pub(super) struct CloudField {
    tables_loaded: bool,
    sets: HashMap<u32, SkyCloudSet>,
    tracks: HashMap<u32, SkyTrackCloudSet>,
    models: HashMap<String, Option<Arc<CloudModel>>>,
    textures: HashMap<String, Option<Handle<Image>>>,
    instances: HashMap<(u32, u32), CloudInstance>,
}

fn table(index: &AssetIndex, path: &str) -> Option<Table> {
    let asset = index.resolve(path).or_else(|| index.find_name(path.rsplit('/').next()?).into_iter().next())?;
    Table::read_file(&asset.path).ok()
}

fn cloud_texture(
    index: &AssetIndex,
    images: &mut Assets<Image>,
    cache: &mut HashMap<String, Option<Handle<Image>>>,
    path: &str,
) -> Option<Handle<Image>> {
    let key = virtual_key(path);
    if let Some(hit) = cache.get(&key) {
        return hit.clone();
    }
    let handle = crate::props::read_asset(index, path)
        .and_then(|bytes| crate::props::model_data_texture(&bytes))
        .map(|image| images.add(image));
    cache.insert(key, handle.clone());
    handle
}

fn cloud_skin_matrices(model: &m3::M3Model) -> Vec<[f32; 16]> {
    m3_skin::skin_matrices(model, m3_skin::sky_clip(model).map_or(0, |clip| clip.start_ms))
}

fn load_cloud_model(
    index: &AssetIndex,
    meshes: &mut Assets<Mesh>,
    images: &mut Assets<Image>,
    textures: &mut HashMap<String, Option<Handle<Image>>>,
    path: &str,
) -> Option<Arc<CloudModel>> {
    let bytes = crate::props::read_asset(index, path)?;
    let model = m3::read_m3(&bytes).ok()?;
    let skin_matrices = cloud_skin_matrices(&model);
    let animated_clip = m3_skin::sky_clip(&model)
        .filter(|clip| clip.start_ms < clip.end_ms && m3_skin::has_bone_motion(&model))
        .map(|clip| (clip.start_ms, clip.end_ms - clip.start_ms));
    let mut parts = Vec::new();
    for mesh in model.meshes.iter().filter(|mesh| {
        mesh.is_visible_default(&model.mesh_display) && (1..=65535).contains(&mesh.vertex_count)
    }) {
        let Some(material) = model.materials.get(mesh.material as usize) else { continue };
        let Some(texture_path) = material.color_texture
            .and_then(|slot| model.textures.get(slot)).map(|texture| texture.name.as_str())
        else { continue };
        let Some(texture) = cloud_texture(index, images, textures, texture_path) else { continue };
        let Some(end) = mesh.start_index.checked_add(mesh.index_count) else { continue };
        let Some(indices) = model.indices.get(mesh.start_index as usize..end as usize) else { continue };
        if indices.iter().any(|&source| source as usize >= model.vertices.len()) {
            continue;
        }
        let mut positions = Vec::new();
        let mut skin_sources = Vec::new();
        let mut uvs = Vec::new();
        let mut remapped = Vec::with_capacity(indices.len());
        let mut remap = HashMap::<u32, u32>::new();
        for &source in indices {
            let index = *remap.entry(source).or_insert_with(|| {
                let vertex = &model.vertices[source as usize];
                let next = positions.len() as u32;
                positions.push(m3_skin::skin_position(&model, &skin_matrices, mesh.bone_start, vertex));
                if animated_clip.is_some() {
                    skin_sources.push((source, mesh.bone_start));
                }
                uvs.push(vertex.uv);
                next
            });
            remapped.push(index);
        }
        if remapped.is_empty() {
            continue;
        }
        let mesh_asset = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
            .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
            .with_inserted_indices(Indices::U32(remapped));
        parts.push(CloudPart {
            mesh: meshes.add(mesh_asset),
            texture,
            tint: Vec4::new(
                material.color_mod[0], material.color_mod[1], material.color_mod[2], material.opacity,
            ),
            dedicated_cloud: material.material_type == 1,
            skin_sources,
        });
    }
    let animation = animated_clip.map(|(start_ms, duration_ms)| {
        CloudAnimation { model, start_ms, duration_ms }
    });
    (!parts.is_empty()).then(|| Arc::new(CloudModel { parts, animation }))
}

fn cloud_transform(camera: Vec3, cloud: &SkyCloud) -> Transform {
    Transform {
        translation: camera + Vec3::from_array(cloud.position),
        rotation: Quat::from_rotation_y(45.0_f32.to_radians()),
        scale: Vec3::splat(cloud.scale),
    }
}

fn shared_params(evaluated: &EvaluatedSky) -> CloudParams {
    let elevation = evaluated.sun_elevation_deg.to_radians();
    let azimuth = evaluated.sun_azimuth_deg.to_radians();
    let direction = Vec3::new(
        azimuth.cos() * elevation.cos(),
        elevation.sin(),
        azimuth.sin() * elevation.cos(),
    );
    CloudParams {
        gradient: evaluated.cloud_gradient.clone(),
        sun_direction: direction.extend(0.0),
        sun_color: evaluated.cloud_sun_color.extend(1.0),
        fog: evaluated.cloud_fog_color.extend(0.0),
        ..default()
    }
}

fn hide_all(field: &CloudField, commands: &mut Commands) {
    for instance in field.instances.values() {
        commands.entity(instance.entity).insert(Visibility::Hidden);
    }
}

/// Update field weights, camera-relative movement, and one bounded resource load.
pub(super) fn update_sky_clouds(
    mut commands: Commands,
    time: Res<Time>,
    sky: Res<SkyManager>,
    client: Res<crate::client_data::ClientFiles>,
    camera: Query<&Transform, With<crate::ParaWorldCamera>>,
    mut field: ResMut<CloudField>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<CloudMaterial>>,
) {
    let (Some(index), Some(evaluated), Ok(camera)) =
        (client.index.as_deref(), sky.current_evaluated.as_ref(), camera.single())
    else {
        hide_all(&field, &mut commands);
        return;
    };
    if std::env::var_os("PARAWORLD_DISABLE_CLOUDS").is_some() {
        hide_all(&field, &mut commands);
        return;
    }
    if !field.tables_loaded {
        field.tables_loaded = true;
        if let Some(table) = table(index, "DB/SkyCloudSet.tbl") {
            match sky_cloud_sets(&table) {
                Ok(sets) => field.sets = sets,
                Err(error) => warn!("SkyCloudSet.tbl: {error}"),
            }
        }
        if let Some(table) = table(index, "DB/SkyTrackCloudSet.tbl") {
            match sky_track_cloud_sets(&table) {
                Ok(tracks) => field.tracks = tracks,
                Err(error) => warn!("SkyTrackCloudSet.tbl: {error}"),
            }
        }
        info!(
            "Cloud field: WorldSky {:?}, sets {:?}, {} table sets / {} tracks",
            sky.current_sky_id, evaluated.cloud_sets, field.sets.len(), field.tracks.len(),
        );
    }

    let placements = build_sky_clouds(
        &field.sets, &field.tracks, &evaluated.cloud_sets, time.elapsed_secs_f64(),
    );
    let active: HashMap<(u32, u32), &SkyCloud> = placements.iter()
        .map(|cloud| ((cloud.set_id, cloud.index), cloud)).collect();
    let obsolete: Vec<_> = field.instances.iter()
        .filter(|(key, instance)| active.get(*key)
            .is_none_or(|cloud| cloud.path != instance.path))
        .map(|(key, _)| *key).collect();
    for key in obsolete {
        if let Some(instance) = field.instances.remove(&key) {
            commands.entity(instance.entity).despawn();
        }
    }

    // Create stable roots without doing any disk or decode work in this pass.
    for cloud in &placements {
        let key = (cloud.set_id, cloud.index);
        if !field.instances.contains_key(&key) {
            let entity = commands.spawn((
                CloudRoot,
                cloud_transform(camera.translation, cloud),
                Visibility::Hidden,
                NoFrustumCulling,
                NotShadowCaster,
            )).id();
            field.instances.insert(key, CloudInstance {
                entity,
                path: cloud.path.clone(),
                model: None,
                materials: Vec::new(),
            });
        }
    }

    // At most one previously unseen model, including its texture(s), per frame.
    let uncached = placements.iter().find_map(|cloud| {
        let key = (cloud.set_id, cloud.index);
        let instance = field.instances.get(&key)?;
        (instance.model.is_none() && !field.models.contains_key(&virtual_key(&cloud.path)))
            .then(|| cloud.path.clone())
    });
    if let Some(path) = uncached {
        let key = virtual_key(&path);
        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            load_cloud_model(index, &mut meshes, &mut images, &mut field.textures, &path)
        })).ok().flatten();
        debug!("Cloud model {path}: {} parts", built.as_ref().map_or(0, |model| model.parts.len()));
        field.models.insert(key, built);
    }

    let shared = shared_params(evaluated);
    let elapsed_ms = time.elapsed().as_millis() as u64;
    let mut animated_models = HashSet::new();
    for cloud in &placements {
        let key = (cloud.set_id, cloud.index);
        let cache_key = virtual_key(&cloud.path);
        let cached_model = field.models.get(&cache_key).cloned().flatten();
        let Some(instance) = field.instances.get_mut(&key) else { continue };
        if instance.model.is_none() {
            instance.model = cached_model;
            if let Some(model) = instance.model.clone() {
                for part in &model.parts {
                    let mut params = shared.clone();
                    params.sun_color.w = f32::from(part.dedicated_cloud);
                    params.tint = part.tint;
                    params.tint.w *= cloud.alpha;
                    let material = materials.add(CloudMaterial {
                        texture: part.texture.clone(), params,
                    });
                    let child = commands.spawn((
                        Mesh3d(part.mesh.clone()),
                        MeshMaterial3d(material.clone()),
                        Transform::default(),
                        InheritedVisibility::default(),
                        NoFrustumCulling,
                        NotShadowCaster,
                    )).id();
                    commands.entity(instance.entity).add_child(child);
                    instance.materials.push(material);
                }
            }
        }

        let visible = instance.model.is_some() && cloud.alpha > 0.0001;
        commands.entity(instance.entity).insert((
            cloud_transform(camera.translation, cloud),
            if visible { Visibility::Visible } else { Visibility::Hidden },
        ));
        if let Some(model) = &instance.model {
            if visible && model.animation.is_some() && animated_models.insert(cache_key) {
                model.animate(elapsed_ms, &mut meshes);
            }
            for (part, handle) in model.parts.iter().zip(&instance.materials) {
                if let Some(mut material) = materials.get_mut(handle) {
                    let mut desired = shared.clone();
                    desired.sun_color.w = f32::from(part.dedicated_cloud);
                    desired.tint = part.tint;
                    desired.tint.w *= cloud.alpha;
                    if material.params != desired {
                        material.params = desired;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_axes_and_camera_relative_transform_match_native_field() {
        let cloud = SkyCloud {
            set_id: 1, index: 0, path: String::new(), scale: 0.5,
            position: [10.0, 200.0, -20.0], alpha: 1.0,
        };
        let transform = cloud_transform(Vec3::new(1000.0, 50.0, -500.0), &cloud);
        assert_eq!(transform.translation, Vec3::new(1010.0, 250.0, -520.0));
        assert_eq!(transform.scale, Vec3::splat(0.5));
        assert!((transform.rotation * Vec3::X - Vec3::new(
            0.5_f32.sqrt(), 0.0, -0.5_f32.sqrt(),
        )).length() < 1e-6);
    }

    fn test_bone(inverse_bind: [f32; 16]) -> m3::M3Bone {
        m3::M3Bone {
            model_bone_id: 0,
            flags: 0,
            parent: -1,
            hash: 0,
            pivot: [0.0; 3],
            bind_world: [0.0; 16],
            inverse_bind,
            tracks: std::array::from_fn(|_| m3::M3BoneTrack::default()),
        }
    }

    fn test_mesh() -> m3::M3Mesh {
        m3::M3Mesh {
            start_index: 0,
            index_count: 3,
            start_vertex: 0,
            vertex_count: 3,
            material: 0,
            bone_start: 0,
            bone_count: 1,
            group: 255,
            cluster: 0,
            geometry: 0,
            flags: 0,
        }
    }

    #[test]
    fn cloud_clip_updates_shared_mesh_and_loops() {
        let mut bone = test_bone(Mat4::IDENTITY.to_cols_array());
        bone.tracks[6] = m3::M3BoneTrack {
            times_ms: vec![1000, 2000],
            values: vec![[0.0; 4], [4.0, 0.0, 0.0, 0.0]],
        };
        let mut meshes = Assets::<Mesh>::default();
        let mesh = meshes.add(Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, vec![[1.0, 0.0, 0.0]]));
        let cloud = CloudModel {
            parts: vec![CloudPart {
                mesh: mesh.clone(),
                texture: Handle::default(),
                tint: Vec4::ONE,
                dedicated_cloud: true,
                skin_sources: vec![(0, 0)],
            }],
            animation: Some(CloudAnimation {
                model: m3::M3Model {
                    bones: vec![bone],
                    bone_map: vec![0],
                    vertices: vec![m3::M3Vertex { pos: [1.0, 0.0, 0.0], ..default() }],
                    ..default()
                },
                start_ms: 1000,
                duration_ms: 1000,
            }),
        };
        for (elapsed_ms, expected_x) in [(0, 1.0), (500, 3.0), (1250, 2.0)] {
            cloud.animate(elapsed_ms, &mut meshes);
            let positions = meshes.get(&mesh).unwrap().attribute(Mesh::ATTRIBUTE_POSITION)
                .unwrap().as_float3().unwrap();
            assert_eq!(positions[0], [expected_x, 0.0, 0.0]);
        }
    }

    #[test]
    fn cloud_rest_pose_uses_inverse_bind_dequantization() {
        let mut inverse_bind = [0.0; 16];
        inverse_bind[0] = 1888.0;
        inverse_bind[5] = 1333.0;
        inverse_bind[10] = 1521.0;
        inverse_bind[15] = 1.0;
        let model = m3::M3Model {
            bones: vec![test_bone(inverse_bind)],
            bone_map: vec![0],
            ..Default::default()
        };
        let skin_matrices = cloud_skin_matrices(&model);
        let vertex = m3::M3Vertex {
            pos: [0.5, 0.25, -0.25],
            bone_weight: [0; 4],
            ..Default::default()
        };
        assert_eq!(
            crate::m3_skin::skin_position(&model, &skin_matrices, test_mesh().bone_start, &vertex),
            [944.0, 333.25, -380.25],
        );
    }

    #[test]
    fn cloud_rest_pose_blends_palette_influences() {
        let identity = [
            1.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
            0.0, 0.0, 0.0, 1.0,
        ];
        let mut twice = identity;
        twice[0] = 2.0;
        twice[5] = 2.0;
        twice[10] = 2.0;
        let model = m3::M3Model {
            bones: vec![test_bone(identity), test_bone(twice)],
            bone_map: vec![0, 1],
            ..Default::default()
        };
        let skin_matrices = cloud_skin_matrices(&model);
        let vertex = m3::M3Vertex {
            pos: [1.0, 2.0, 3.0],
            bone_idx: [0, 1, 0, 0],
            bone_weight: [128, 127, 0, 0],
            ..Default::default()
        };
        let actual = crate::m3_skin::skin_position(&model, &skin_matrices, test_mesh().bone_start, &vertex);
        let expected = [382.0 / 255.0, 764.0 / 255.0, 1146.0 / 255.0];
        for axis in 0..3 {
            assert!((actual[axis] - expected[axis]).abs() < 1e-6);
        }
    }

    #[test]
    fn cloud_sequence_150_applies_native_parent_transform_order() {
        let identity = Mat4::IDENTITY.to_cols_array();
        let mut root = test_bone(identity);
        root.tracks[0] = m3::M3BoneTrack {
            times_ms: vec![0], values: vec![[2.0, 3.0, 4.0, 0.0]],
        };
        root.tracks[6] = m3::M3BoneTrack {
            times_ms: vec![0], values: vec![[10.0, 20.0, 30.0, 0.0]],
        };
        let mut child = test_bone(identity);
        child.parent = 0;
        child.tracks[0] = m3::M3BoneTrack {
            times_ms: vec![0], values: vec![[1.0, 1.0, 1.0, 0.0]],
        };
        child.tracks[2] = m3::M3BoneTrack {
            times_ms: vec![0], values: vec![[2.0, 3.0, 4.0, 0.0]],
        };
        let half_turn = 0.5_f32.sqrt();
        child.tracks[4] = m3::M3BoneTrack {
            times_ms: vec![0], values: vec![[0.0, 0.0, half_turn, half_turn]],
        };
        child.tracks[6] = m3::M3BoneTrack {
            times_ms: vec![0], values: vec![[1.0, 2.0, 3.0, 0.0]],
        };
        let model = m3::M3Model {
            bones: vec![root, child],
            bone_map: vec![1],
            clips: vec![m3::M3Clip {
                anim_id: 150, variant: 0, start_ms: 0, end_ms: 16_667, speed: 0.0,
            }],
            ..Default::default()
        };
        let skin_matrices = cloud_skin_matrices(&model);
        let vertex = m3::M3Vertex {
            pos: [1.0, 0.0, 0.0],
            ..Default::default()
        };
        let actual = crate::m3_skin::skin_position(&model, &skin_matrices, test_mesh().bone_start, &vertex);
        let expected = [12.0, 27.0, 42.0];
        for axis in 0..3 {
            assert!((actual[axis] - expected[axis]).abs() < 1e-5);
        }
    }

    #[test]
    fn shader_parameters_keep_cloud_sun_separate_from_surface_lighting() {
        let mut evaluated = EvaluatedSky::default();
        evaluated.sun_elevation_deg = 30.0;
        evaluated.sun_azimuth_deg = 90.0;
        evaluated.cloud_sun_color = Vec3::new(0.8, 0.6, 0.4);
        evaluated.cloud_fog_color = Vec3::new(0.1, 0.2, 0.3);
        let params = shared_params(&evaluated);
        assert!((params.sun_direction.y - 0.5).abs() < 1e-6);
        assert!((params.sun_direction.x).abs() < 1e-6);
        assert_eq!(params.sun_color, Vec4::new(0.8, 0.6, 0.4, 1.0));
        assert_eq!(params.fog, Vec4::new(0.1, 0.2, 0.3, 0.0));
    }
}
