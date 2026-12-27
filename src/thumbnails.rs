//! Preview pictures of library models, rendered off screen a few at a time and
//! kept for the session.
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use bevy::camera::{RenderTarget, visibility::RenderLayers};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
use bevy::render::{Render, RenderApp, RenderSystems};
use bevy::render::gpu_readback::{Readback, ReadbackComplete};
use bevy::render::render_resource::{PipelineCache, TextureFormat, TextureUsages};
use bevy_egui::{EguiTextureHandle, EguiUserTextures, egui};

use wildstar_formats::assets::AssetIndex;
use crate::m3_layers::M3LayerMaterial;

/// Picture edge in pixels.
pub const SIZE: u32 = 256;
/// Models rendered at the same time, each on its own render layer.
const SLOTS: usize = 4;
const FIRST_LAYER: usize = 7;
/// Frames until textures are uploaded, counted while no shader is being built.
const FRAMES: u32 = 30;
const FIRST_FRAMES: u32 = 120;
/// Frames after which a picture is taken in any case.
const MOST_FRAMES: u32 = 900;

/// Whether the renderer is still building shaders; without them models are missing.
#[derive(Resource, Clone, Default)]
struct Building(Arc<AtomicBool>);

pub struct ThumbnailPlugin;

impl Plugin for ThumbnailPlugin {
    fn build(&self, app: &mut App) {
        let building = Building::default();
        app.init_resource::<Thumbnails>().insert_resource(building.clone()).add_systems(Update, render_thumbnails);
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            render.insert_resource(building).add_systems(Render,
                (|cache: Res<PipelineCache>, building: Res<Building>| building.0.store(cache.waiting_pipelines().next().is_some(), Ordering::Relaxed))
                    .in_set(RenderSystems::Cleanup));
        }
    }
}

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
    waited: u32,
}

#[derive(Resource, Default)]
pub struct Thumbnails {
    done: HashMap<String, Thumb>,
    /// Models on the visible library page, in display order.
    wanted: Vec<String>,
    /// Models of the kit palette, drawn before those.
    first: Vec<String>,
    jobs: [Option<Job>; SLOTS],
    lit: bool,
    /// Drawn pictures, to be read again for `asked`.
    images: HashMap<String, Handle<Image>>,
    /// Models whose pixels are wanted, and whether they are being read.
    asked: HashMap<String, bool>,
    /// Their pixels, four bytes each.
    pixels: Arc<Mutex<HashMap<String, Vec<u8>>>>,
}
impl Thumbnails {
    pub fn get(&self, path: &str) -> Option<Thumb> {
        self.done.get(path).copied()
    }
    /// Draw these models and keep the pixels for `picture`.
    pub fn ask(&mut self, paths: &[String]) {
        for path in paths { self.asked.entry(path.clone()).or_default(); }
    }
    /// The pixels of an asked model once they are there, `Some(None)` if it cannot be drawn.
    pub fn picture(&self, path: &str) -> Option<Option<Vec<u8>>> {
        if matches!(self.get(path), Some(Thumb::Failed)) { return Some(None); }
        self.pixels.lock().unwrap().get(path).cloned().map(Some)
    }
    pub fn want_first(&mut self, paths: Vec<String>) { self.first = paths; }
    pub fn want(&mut self, paths: Vec<String>) {
        self.wanted = paths;
    }
}

fn render_thumbnails(
    mut commands: Commands,
    building: Res<Building>,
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
        job.waited += 1;
        if !building.0.load(Ordering::Relaxed) { job.frames += 1; }
        if job.frames < frames_needed && job.waited < MOST_FRAMES {
            continue;
        }
        let job = slot.take().expect("checked above");
        commands.entity(job.root).despawn();
        commands.entity(job.camera).despawn();
        thumbs.images.insert(job.path.clone(), job.image.clone());
        let id = textures.add_image(EguiTextureHandle::Strong(job.image));
        thumbs.done.insert(job.path, Thumb::Ready(id));
    }

    for (path, reading) in thumbs.asked.iter_mut().filter(|a| !*a.1) {
        let Some(image) = thumbs.images.get(path) else { continue };
        *reading = true;
        let (path, pixels) = (path.clone(), thumbs.pixels.clone());
        commands.spawn(Readback::texture(image.clone())).observe(move |read: On<ReadbackComplete>, mut commands: Commands| {
            pixels.lock().unwrap().insert(path.clone(), read.data.clone());
            commands.entity(read.entity).try_despawn();
        });
    }

    let changed = crate::godot_project::take_changed();
    if !changed.is_empty() { crate::clutter_native::renew(); }
    for path in changed {
        thumbs.done.remove(&path);
        thumbs.images.remove(&path);
        // Pictures already read for an AI client show the old shape too.
        thumbs.asked.remove(&path);
        thumbs.pixels.lock().unwrap().remove(&path);
    }
    // Scenes of a Godot project need no game client.
    let none = AssetIndex::default();
    let index = client.index.as_deref().unwrap_or(&none);
    let Some(slot) = thumbs.jobs.iter().position(Option::is_none) else { return };
    let busy = |path: &str| thumbs.jobs.iter().flatten().any(|j| j.path == path);
    let Some(path) = thumbs.asked.keys().chain(&thumbs.first).chain(&thumbs.wanted).find(|p| (client.index.is_some() || crate::godot_project::is_scene(p)) && !thumbs.done.contains_key(*p) && !busy(p)).cloned() else {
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
    let mut image = Image::new_target_texture(SIZE, SIZE, TextureFormat::Rgba8UnormSrgb, None);
    image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    let image = images.add(image);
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
    thumbs.jobs[slot] = Some(Job { path, root, camera, image, frames: 0, waited: 0 });
}
