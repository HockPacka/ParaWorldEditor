//! Preview pictures of library models, rendered off screen a few at a time and
//! kept for the session.
use std::collections::HashMap;

use bevy::camera::{RenderTarget, visibility::RenderLayers};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy_egui::{EguiTextureHandle, EguiUserTextures, egui};

use crate::m3_layers::M3LayerMaterial;

/// Picture edge in pixels.
const SIZE: u32 = 192;
/// Models rendered at the same time, each on its own render layer.
const SLOTS: usize = 4;
const FIRST_LAYER: usize = 7;
/// Frames until textures are uploaded and shaders are built.
const FRAMES: u32 = 30;
const FIRST_FRAMES: u32 = 120;

#[derive(Clone, Copy)]
pub enum Thumb {
    Ready(egui::TextureId),
    Failed,
}

struct Job {
    path: String,
    root: Entity,
    camera: Entity,
    image: Handle<Image>,
    frames: u32,
}

#[derive(Resource, Default)]
pub struct Thumbnails {
    done: HashMap<String, Thumb>,
    /// Models on the visible library page, in display order.
    wanted: Vec<String>,
    jobs: [Option<Job>; SLOTS],
    lit: bool,
}
impl Thumbnails {
    pub fn get(&self, path: &str) -> Option<Thumb> {
        self.done.get(path).copied()
    }
    pub fn want(&mut self, paths: Vec<String>) {
        self.wanted = paths;
    }
}

pub fn render_thumbnails(
    mut commands: Commands,
    mut thumbs: ResMut<Thumbnails>,
    client: Res<crate::client_data::ClientFiles>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut layered: ResMut<Assets<M3LayerMaterial>>,
    mut images: ResMut<Assets<Image>>,
    mut textures: ResMut<EguiUserTextures>,
) {
    let thumbs = &mut *thumbs;
    let frames_needed = if thumbs.done.is_empty() { FIRST_FRAMES } else { FRAMES };
    for slot in &mut thumbs.jobs {
        let Some(job) = slot else { continue };
        job.frames += 1;
        if job.frames < frames_needed {
            continue;
        }
        let job = slot.take().expect("checked above");
        commands.entity(job.root).despawn();
        commands.entity(job.camera).despawn();
        let id = textures.add_image(EguiTextureHandle::Strong(job.image));
        thumbs.done.insert(job.path, Thumb::Ready(id));
    }

    let Some(index) = client.index.as_deref() else { return };
    let Some(slot) = thumbs.jobs.iter().position(Option::is_none) else { return };
    let busy = |path: &str| thumbs.jobs.iter().flatten().any(|j| j.path == path);
    let Some(path) = thumbs.wanted.iter().find(|p| !thumbs.done.contains_key(*p) && !busy(p)).cloned() else {
        return;
    };
    let mut budget = 1;
    let model = client.prop_models.load(index, &mut meshes, &mut materials, &mut layered, &mut images,
        &path, &mut budget);
    let (mut low, mut high) = (Vec3::MAX, Vec3::MIN);
    for part in model.iter().flat_map(|m| &m.parts) {
        let Some(VertexAttributeValues::Float32x3(positions)) =
            meshes.get(&part.mesh).and_then(|m| m.attribute(Mesh::ATTRIBUTE_POSITION)) else { continue };
        for &p in positions {
            low = low.min(Vec3::from_array(p));
            high = high.max(Vec3::from_array(p));
        }
    }
    let Some(model) = model.filter(|_| low.x <= high.x) else {
        thumbs.done.insert(path, Thumb::Failed);
        return;
    };

    if !thumbs.lit {
        thumbs.lit = true;
        commands.spawn((
            DirectionalLight { illuminance: 9000.0, ..default() },
            Transform::from_xyz(2.0, 4.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y),
            RenderLayers::from_layers(&std::array::from_fn::<usize, SLOTS, _>(|i| FIRST_LAYER + i)),
        ));
    }
    let layer = RenderLayers::layer(FIRST_LAYER + slot);
    let root = commands.spawn((Transform::default(), Visibility::default())).id();
    for part in &model.parts {
        let child = if let Some(material) = &part.layered {
            commands.spawn((Mesh3d(part.mesh.clone()), MeshMaterial3d(material.clone()), layer.clone())).id()
        } else {
            commands.spawn((Mesh3d(part.mesh.clone()), MeshMaterial3d(part.material.clone()), layer.clone())).id()
        };
        commands.entity(root).add_child(child);
    }
    let image = images.add(Image::new_target_texture(SIZE, SIZE, TextureFormat::Rgba8UnormSrgb, None));
    let centre = (low + high) * 0.5;
    let radius = ((high - low).length() * 0.5).max(0.05);
    let fov = 35f32.to_radians();
    let distance = radius / (fov * 0.5).sin();
    let camera = commands.spawn((
        Camera3d::default(),
        Camera {
            order: -1 - slot as isize,
            clear_color: ClearColorConfig::Custom(Color::srgb(0.22, 0.21, 0.26)),
            ..default()
        },
        RenderTarget::Image(image.clone().into()),
        Projection::Perspective(PerspectiveProjection {
            fov, near: distance * 0.01, far: distance * 10.0, ..default()
        }),
        Tonemapping::None,
        DebandDither::Disabled,
        Msaa::Off,
        Transform::from_translation(centre + Vec3::new(0.7, 0.45, 0.75).normalize() * distance)
            .looking_at(centre, Vec3::Y),
        layer,
    )).id();
    thumbs.jobs[slot] = Some(Job { path, root, camera, image, frames: 0 });
}
