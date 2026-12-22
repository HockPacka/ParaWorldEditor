//! Self-test of the terrain splat shader without any WildStar data:
//! `PARAWORLD_SPLAT_DEMO=out.png paraworld` renders procedural layers, saves a screenshot and exits.
use bevy::asset::RenderAssetUsages;
use bevy::camera::RenderTarget;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::pbr::ExtendedMaterial;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat, TextureUsages};
use bevy::render::view::screenshot::{save_to_disk, Screenshot, ScreenshotCaptured};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::terrain_splat::{SplatData, SplatLayer, TerrainMaterial, TerrainSplatPlugin,
    CELLS_PER_SIDE, SPLAT_CELL_SAMPLES, SPLAT_MAP_SIDE};

const SIDE: usize = 128;

#[derive(Resource)]
struct Out(String);

/// Capture the editor's AREA or model preview even when its window is occluded.
pub struct CaptureAreaPlugin;

impl Plugin for CaptureAreaPlugin {
    fn build(&self, app: &mut App) {
        if let Some(path) = std::env::var_os("PARAWORLD_AREA_CAPTURE") {
            let delay_ms = std::env::var("PARAWORLD_AREA_CAPTURE_DELAY_MS").ok()
                .and_then(|value| value.parse().ok()).unwrap_or(8000);
            app.insert_resource(AreaCapturePath(path.into(), Duration::from_millis(delay_ms)))
                .add_systems(Startup, setup_area_capture.after(crate::setup_scene))
                .add_systems(PostUpdate, capture_area);
        }
    }
}

#[derive(Resource)]
struct AreaCapturePath(PathBuf, Duration);

#[derive(Resource)]
struct AreaCaptureImage(Handle<Image>);

fn setup_area_capture(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    world_camera: Single<Entity, With<crate::ParaWorldCamera>>,
    mut ui_cameras: Query<&mut Camera, (With<Camera2d>, Without<crate::ParaWorldCamera>)>,
) {
    let mut image = Image::new_target_texture(1280, 760, TextureFormat::Bgra8UnormSrgb, None);
    image.texture_descriptor.usage |= TextureUsages::COPY_SRC;
    let handle = images.add(image);
    commands.entity(*world_camera).insert(RenderTarget::Image(handle.clone().into()));
    commands.insert_resource(AreaCaptureImage(handle));
    for mut camera in &mut ui_cameras {
        camera.is_active = false;
    }
}

fn capture_area(
    mut commands: Commands,
    loaded: Res<crate::LoadedArea>,
    sky: Res<crate::sky::SkyManager>,
    mut orbit: ResMut<crate::OrbitCamera>,
    out: Res<AreaCapturePath>,
    capture: Res<AreaCaptureImage>,
    mut ready_since: Local<Option<Instant>>,
    mut requested: Local<bool>,
) {
    let sky_capture = std::env::var_os("PARAWORLD_SKY_CAPTURE").is_some();
    let model_preview = loaded.preview_model.is_some();
    if (loaded.tile.is_none() && !sky_capture && !model_preview) || sky.current_sky_id.is_none() {
        *ready_since = None;
        return;
    }
    let since = ready_since.get_or_insert_with(|| {
        if model_preview {
            orbit.distance *= 0.68;
            orbit.yaw = 0.35;
            orbit.pitch = 0.28;
        } else if sky_capture && loaded.tile.is_some() {
            orbit.is_first_person = true;
            orbit.eye = orbit.focus + Vec3::Y * 20.0;
            orbit.yaw = std::env::var("PARAWORLD_SKY_CAPTURE_YAW").ok()
                .and_then(|value| value.parse().ok()).unwrap_or(0.25);
            orbit.pitch = std::env::var("PARAWORLD_SKY_CAPTURE_PITCH").ok()
                .and_then(|value| value.parse().ok()).unwrap_or(0.35);
        } else if loaded.tile.is_some() && !orbit.is_first_person {
            orbit.distance = 390.0;
            orbit.pitch = 0.22;
        }
        Instant::now()
    });
    // Let the first opaque and transparent material pipelines finish compiling.
    if !*requested && since.elapsed() >= out.1 {
        *requested = true;
        let mut save = save_to_disk(out.0.clone());
        commands.spawn(Screenshot::image(capture.0.clone())).observe(
            move |captured: On<ScreenshotCaptured>, mut exit: MessageWriter<AppExit>| {
                save(captured);
                exit.write(AppExit::Success);
            },
        );
    }
}

pub fn run(out: String) {
    App::new()
        .insert_resource(Out(out))
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window { resolution: (900, 560).into(), ..default() }),
            ..default()
        }))
        .add_plugins(TerrainSplatPlugin)
        .add_systems(Startup, setup)
        .add_systems(Update, capture)
        .run();
}

fn mips(base: Vec<u8>) -> Vec<u8> {
    let mut out = base.clone();
    let (mut prev, mut size) = (base, SIDE);
    while size > 1 {
        let n = size / 2;
        let mut next = vec![0u8; n * n * 4];
        for y in 0..n {
            for x in 0..n {
                for c in 0..4 {
                    let at = |dx: usize, dy: usize| prev[((y * 2 + dy) * size + x * 2 + dx) * 4 + c] as u32;
                    next[(y * n + x) * 4 + c] = ((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1) + 2) / 4) as u8;
                }
            }
        }
        out.extend_from_slice(&next);
        prev = next;
        size = n;
    }
    out
}

fn layer_pixels(layer: usize) -> (Vec<u8>, Vec<u8>) {
    let mut color = Vec::new();
    let mut normal = Vec::new();
    for y in 0..SIDE {
        for x in 0..SIDE {
            let (fx, fy) = (x as f32 / SIDE as f32, y as f32 / SIDE as f32);
            let wave = (fx * std::f32::consts::TAU * 4.0).sin() * (fy * std::f32::consts::TAU * 4.0).sin();
            let rgb = match layer {
                0 => [60.0 + 40.0 * wave, 140.0 + 30.0 * wave, 50.0], // grass
                1 => [200.0, 170.0 + 30.0 * wave, 80.0],              // path
                _ => [110.0 + 25.0 * wave, 105.0, 100.0],            // rock
            };
            let edge = x < 2 || y < 2; // visible tile seams prove the repeat
            let k = if edge { 0.4 } else { 1.0 };
            color.extend_from_slice(&[(rgb[0] * k) as u8, (rgb[1] * k) as u8, (rgb[2] * k) as u8, 255]);
            let (nx, ny) = (wave * 0.4, (fx * 25.0).cos() * 0.1);
            let n = Vec3::new(nx, ny, 1.0).normalize();
            normal.extend_from_slice(&[((n.x * 0.5 + 0.5) * 255.0) as u8, ((0.5 - n.y * 0.5) * 255.0) as u8, 0, 255]);
        }
    }
    (mips(color), mips(normal))
}

fn splat_data() -> SplatData {
    let (mut albedo, mut normals) = (Vec::new(), Vec::new());
    for layer in 0..3 {
        let (c, n) = layer_pixels(layer);
        albedo.extend(c);
        normals.extend(n);
    }
    let image = |data: Vec<u8>, w: usize, layers: usize, format, levels: u32| {
        let mut image = Image::new_uninit(
            Extent3d { width: w as u32, height: w as u32, depth_or_array_layers: layers as u32 },
            TextureDimension::D2,
            format,
            RenderAssetUsages::default(),
        );
        image.data = Some(data);
        image.texture_descriptor.mip_level_count = levels;
        image
    };
    let levels = (SIDE as f32).log2() as u32 + 1;
    let mut albedo_img = image(albedo, SIDE, 3, TextureFormat::Rgba8UnormSrgb, levels);
    albedo_img.sampler = bevy::image::ImageSampler::Descriptor(bevy::image::ImageSamplerDescriptor {
        address_mode_u: bevy::image::ImageAddressMode::Repeat,
        address_mode_v: bevy::image::ImageAddressMode::Repeat,
        mag_filter: bevy::image::ImageFilterMode::Linear,
        min_filter: bevy::image::ImageFilterMode::Linear,
        mipmap_filter: bevy::image::ImageFilterMode::Linear,
        ..default()
    });
    const MAP: usize = SPLAT_MAP_SIDE;
    let mut weights = vec![0u8; MAP * MAP * 4];
    let mut tint = vec![128u8; MAP * MAP * 4];
    for z in 0..MAP {
        for x in 0..MAP {
            let p = (z * MAP + x) * 4;
            let x = x - x / SPLAT_CELL_SAMPLES;
            let z = z - z / SPLAT_CELL_SAMPLES;
            let fx = x as f32 / (MAP - CELLS_PER_SIDE) as f32;
            let path = (1.0 - ((fx - 0.5 + (z as f32 / 90.0).sin() * 0.08).abs() * 14.0)).clamp(0.0, 1.0);
            weights[p] = ((1.0 - path) * 255.0) as u8; // slot 0 = grass
            weights[p + 1] = (path * 255.0) as u8;     // slot 1 = path
            tint[p + 3] = 255;
        }
    }
    // cell slots: grass, path, rock, none (rock stays unused: weight 0)
    let mut cells = Vec::new();
    for _ in 0..CELLS_PER_SIDE * CELLS_PER_SIDE {
        cells.extend_from_slice(&[0u8, 1, 2, 255]);
    }
    let mut cell_layers = image(cells, CELLS_PER_SIDE, 1, TextureFormat::Rgba8Unorm, 1);
    cell_layers.sampler = bevy::image::ImageSampler::nearest();
    SplatData {
        albedo: albedo_img,
        normals: image(normals, SIDE, 3, TextureFormat::Rgba8Unorm, levels),
        weights: {
            let mut image = image(weights, MAP, 1, TextureFormat::Rgba8Unorm, 1);
            image.sampler = bevy::image::ImageSampler::linear();
            image
        },
        authoring_weights: Vec::new(),
        tint: image(tint, MAP, 1, TextureFormat::Rgba8Unorm, 1),
        cell_layers,
        layer_side: SIDE,
        layers: vec![crate::terrain_material::LoadedLayer::from_parts(SplatLayer {
            world_layer: 0,
            repeats_per_meter: 0.25,
            projection: Default::default(),
            height_blend: None,
            material: 0,
        }, true, Default::default()); 3],
        has_normals: true,
        layer_count: 3,
    }
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<TerrainMaterial>>,
    mut images: ResMut<Assets<Image>>,
) {
    let n = 64usize;
    let (mut pos, mut nor, mut uv, mut idx) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let height = |x: f32, z: f32| (x * 0.03).sin() * 3.0 + (z * 0.02).cos() * 2.0;
    for z in 0..=n {
        for x in 0..=n {
            let (wx, wz) = (x as f32 / n as f32 * 512.0 - 256.0, z as f32 / n as f32 * 512.0 - 256.0);
            pos.push([wx, height(wx, wz), wz]);
            let dx = (height(wx + 1.0, wz) - height(wx - 1.0, wz)) / 2.0;
            let dz = (height(wx, wz + 1.0) - height(wx, wz - 1.0)) / 2.0;
            nor.push(Vec3::new(-dx, 1.0, -dz).normalize().to_array());
            uv.push([x as f32 / n as f32, z as f32 / n as f32]);
        }
    }
    for z in 0..n {
        for x in 0..n {
            let a = (z * (n + 1) + x) as u32;
            idx.extend_from_slice(&[a, a + n as u32 + 1, a + 1, a + 1, a + n as u32 + 1, a + n as u32 + 2]);
        }
    }
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default());
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, nor);
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
    mesh.insert_attribute(Mesh::ATTRIBUTE_TANGENT, vec![[1.0f32, 0.0, 0.0, 1.0]; (n + 1) * (n + 1)]);
    mesh.insert_indices(Indices::U32(idx));
    commands.spawn((
        Mesh3d(meshes.add(mesh)),
        MeshMaterial3d(materials.add(ExtendedMaterial {
            base: StandardMaterial { base_color: Color::WHITE, perceptual_roughness: 0.85, cull_mode: None, ..default() },
            extension: splat_data().into_extension(&mut images, true),
        })),
    ));
    commands.spawn((DirectionalLight { illuminance: 12000.0, ..default() },
        Transform::from_xyz(-40.0, 60.0, 30.0).looking_at(Vec3::ZERO, Vec3::Y)));
    commands.spawn((Camera3d::default(), Transform::from_xyz(0.0, 12.0, 70.0).looking_at(Vec3::new(0.0, 0.0, 0.0), Vec3::Y)));
}

fn capture(mut commands: Commands, out: Res<Out>, mut frame: Local<u32>) {
    *frame += 1;
    if *frame == 90 {
        commands.spawn(Screenshot::primary_window()).observe(save_to_disk(out.0.clone()));
    }
    if *frame == 150 {
        std::process::exit(0);
    }
}

/// `PARAWORLD_PROP_DEMO=out.png PARAWORLD_PROP_MODEL=file.m3`: renders a model with the real material parameters
/// (blend mode, colour multiplier, gloss, glow, opacity) but without textures, which need ClientData.
pub fn run_prop(model: String, out: String) {
    App::new()
        .insert_resource(Out(out))
        .insert_resource(ModelFile(model))
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window { resolution: (900, 560).into(), ..default() }),
            ..default()
        }))
        .add_systems(Startup, setup_prop)
        .add_systems(Update, capture)
        .run();
}

#[derive(Resource)]
struct ModelFile(String);

fn setup_prop(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    file: Res<ModelFile>,
) {
    use crate::props::{m3_geometry, standard_material};
    let data = std::fs::read(&file.0).expect("read model");
    let parts = m3_geometry(&data).expect("decode model");
    // A flat normal map exercises the tangent path of real models.
    let flat = images.add(Image::new(
        Extent3d { width: 4, height: 4, depth_or_array_layers: 1 },
        TextureDimension::D2,
        [128u8, 128, 255, 255].repeat(16),
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::default(),
    ));
    let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
    for (geometry, desc) in parts {
        for p in &geometry.positions {
            lo = lo.min(Vec3::from(*p));
            hi = hi.max(Vec3::from(*p));
        }
        let mut mesh = geometry.into_mesh();
        mesh.generate_tangents().expect("tangents");
        let material = standard_material(crate::props::ModelKind::M3, &desc, None, Some(flat.clone()));
        commands.spawn((Mesh3d(meshes.add(mesh)), MeshMaterial3d(materials.add(material))));
    }
    let center = (lo + hi) * 0.5;
    let radius = (hi - lo).length().max(1.0);
    commands.spawn((DirectionalLight { illuminance: 9000.0, ..default() },
        Transform::from_xyz(-1.0, 2.0, 1.5).looking_at(Vec3::ZERO, Vec3::Y)));
    commands.spawn((Camera3d::default(),
        Transform::from_translation(center + Vec3::new(0.4, 0.3, 1.0).normalize() * radius * 1.1).looking_at(center, Vec3::Y)));
}
