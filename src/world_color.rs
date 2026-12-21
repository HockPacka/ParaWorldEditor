use std::{collections::HashMap, path::PathBuf};

use bevy::asset::{RenderAssetUsages, embedded_asset};
use bevy::core_pipeline::{Core3d, Core3dSystems, FullscreenShader, tonemapping::tonemapping};
use bevy::prelude::*;
use bevy::render::{
    Render, RenderApp, RenderStartup, RenderSystems,
    extract_component::{
        ComponentUniforms, DynamicUniformIndex, ExtractComponent, ExtractComponentPlugin,
        UniformComponentPlugin,
    },
    render_asset::RenderAssets,
    render_resource::{
        BindGroup, BindGroupEntries, BindGroupLayout, BindGroupLayoutDescriptor,
        BindGroupLayoutEntries, BindingResource, BindingType, BufferId, CachedRenderPipelineId,
        ColorTargetState, ColorWrites, Extent3d, FilterMode, FragmentState, LoadOp, Operations,
        PipelineCache, RenderPassColorAttachment, RenderPassDescriptor, RenderPipelineDescriptor,
        Sampler, SamplerBindingType, SamplerDescriptor, ShaderStages, ShaderType, StoreOp,
        TexelCopyBufferLayout, TextureDescriptor, TextureDimension, TextureFormat,
        TextureSampleType, TextureUsages, TextureView, TextureViewDescriptor, TextureViewDimension,
        binding_types::{sampler, texture_2d, uniform_buffer},
    },
    renderer::{RenderContext, RenderDevice, RenderQueue, ViewQuery},
    sync_world::MainEntity,
    texture::{FallbackImage, GpuImage},
    view::{
        ExtractedView, Msaa, ViewDepthStencilTexture, ViewTarget, ViewUniform, ViewUniformOffset,
        ViewUniforms,
    },
};
use wildstar_formats::tex::{COLOR_LUT_SIDE, decode_color_lut};

const INTERMEDIATE_HDR_FORMAT: TextureFormat = TextureFormat::Rgba16Float;
const BLOOM_PYRAMID_LEVELS: usize = 5;

/// SKY `Screen` track (`0x2F8`) fields driving WildStar's post-processing chain:
/// `BrightPassPS` / `AccPS`, `WorldPS` and `scatterPS`.
#[derive(Clone, Copy, Debug, PartialEq, ShaderType)]
pub(super) struct ScreenColor {
    /// `[0..4]`: SepiaR, SepiaG, SepiaB, SepiaA.
    pub sepia: Vec4,
    /// `[6..10]`: Saturation, Contrast, Brightness, Gamma.
    pub controls: Vec4,
    /// `[15..18]`: BloomBright, BloomAdd, BloomExp, and final `ppp_gamma` (`1.0`).
    pub bloom: Vec4,
    /// `[18..22]`: Decay, Weight, Exposure, Alpha for radial `scatterPS` light shafts.
    pub scatter: Vec4,
}

impl Default for ScreenColor {
    fn default() -> Self {
        // Empty-track defaults verified against the client.
        Self {
            sepia: Vec4::new(0.5, 0.5, 0.5, 1.0),
            controls: Vec4::ONE,
            bloom: Vec4::new(1.3, 1.0, 1.0, 1.0),
            scatter: Vec4::ZERO,
        }
    }
}

impl ScreenColor {
    pub const ZERO: Self = Self {
        sepia: Vec4::ZERO,
        controls: Vec4::ZERO,
        bloom: Vec4::ZERO,
        scatter: Vec4::ZERO,
    };

    pub fn from_track(values: &[f32]) -> Option<Self> {
        let sepia = Vec4::from_slice(values.get(..4)?);
        let controls = Vec4::from_slice(values.get(6..10)?);
        if !(sepia.is_finite() && controls.is_finite() && controls.w > 0.0) {
            return None;
        }
        let bloom = values
            .get(15..18)
            .map(|b| Vec4::new(b[0], b[1], b[2], 1.0))
            .filter(|b| b.is_finite() && b.z > 0.0)
            .unwrap_or(Self::default().bloom);
        let scatter = values
            .get(18..22)
            .map(Vec4::from_slice)
            .filter(|s| s.is_finite())
            .unwrap_or(Vec4::ZERO);
        Some(Self {
            sepia,
            controls,
            bloom,
            scatter,
        })
    }
}

#[derive(Component, Clone, Copy, Debug, Default, PartialEq, ExtractComponent, ShaderType)]
#[extract_app(RenderApp)]
pub(super) struct WorldColor {
    pub screen: ScreenColor,
    pub lut_weights: Vec4,
    /// `xyz` = normalized direction toward sun (`-sun_direction`), `w` = `1.0` when sky is active.
    pub to_sun: Vec4,
    /// `x` = WorldPS grading, `y` = HDR Bloom, `z` = scatterPS light shafts, `w` = WildStar FXAA.
    pub flags: UVec4,
}

impl WorldColor {
    fn scatter_active(&self) -> bool {
        self.flags.z != 0
            && self.to_sun.w > 0.0
            && self.screen.scatter.y > 1e-5
            && self.screen.scatter.z > 1e-5
            && self.screen.scatter.w > 1e-5
    }

    fn bloom_active(&self) -> bool {
        self.flags.y != 0 && self.screen.bloom.y > 1e-5
    }

    fn grading_non_identity(&self) -> bool {
        self.flags.x != 0
            && (self.lut_weights != Vec4::ZERO
                || self.screen.controls != Vec4::ONE
                || (self.screen.bloom.w - 1.0).abs() > 1e-5)
    }

    fn fxaa_active(&self) -> bool {
        self.flags.w != 0
    }

    fn any_active(&self) -> bool {
        self.scatter_active()
            || self.bloom_active()
            || self.grading_non_identity()
            || self.fxaa_active()
    }
}

#[derive(Component, Clone, Default, PartialEq, ExtractComponent)]
#[extract_app(RenderApp)]
pub(super) struct WorldColorLuts([Option<Handle<Image>>; 4]);

pub(super) fn update_world_color(
    state: Res<crate::ParaWorldState>,
    sky: Res<crate::sky::SkyManager>,
    client: Res<crate::client_data::ClientFiles>,
    loaded: Res<crate::LoadedArea>,
    mut images: ResMut<Assets<Image>>,
    mut cached: Local<HashMap<PathBuf, Option<Handle<Image>>>>,
    mut cameras: Query<(&mut WorldColor, &mut WorldColorLuts), With<crate::ParaWorldCamera>>,
) {
    let mut params = WorldColor::default();
    let mut luts = WorldColorLuts::default();
    if state.tint.debug_mode == 0 {
        params.flags.w = u32::from(state.sky_fxaa);
        if loaded.preview_model.is_none()
            && let Some(eval) = &sky.current_evaluated
        {
            params.screen = eval.screen_color;
            let to_sun = (-eval.sun_direction).normalize_or_zero();
            if to_sun.length_squared() > 0.5 {
                params.to_sun = to_sun.extend(1.0);
            }
            params.flags.x = u32::from(state.sky_color_grading);
            params.flags.y = u32::from(state.sky_hdr_bloom);
            params.flags.z = u32::from(state.sky_light_shafts);
            if state.sky_color_grading
                && let Some(index) = &client.index
            {
                for (slot, (path, weight)) in eval.color_luts.iter().take(4).enumerate() {
                    let Some(file) = index.resolve(path) else {
                        continue;
                    };
                    let handle = cached.entry(file.path.clone()).or_insert_with(|| {
                        let bytes = std::fs::read(&file.path).ok()?;
                        let rgba = decode_color_lut(&bytes).ok()?;
                        Some(images.add(Image::new(
                            Extent3d {
                                width: COLOR_LUT_SIDE,
                                height: COLOR_LUT_SIDE,
                                depth_or_array_layers: COLOR_LUT_SIDE,
                            },
                            TextureDimension::D3,
                            rgba,
                            TextureFormat::Rgba8Unorm,
                            RenderAssetUsages::default(),
                        )))
                    });
                    if let Some(handle) = handle {
                        luts.0[slot] = Some(handle.clone());
                        params.lut_weights[slot] = *weight;
                    }
                }
            }
        }
    }
    for (mut color, mut textures) in &mut cameras {
        color.set_if_neq(params);
        textures.set_if_neq(luts.clone());
    }
}

pub(super) struct WorldColorPlugin;

impl Plugin for WorldColorPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "world_color.wesl");
        embedded_asset!(app, "post_bloom.wesl");
        embedded_asset!(app, "post_scatter.wesl");
        embedded_asset!(app, "post_scatter_mask.wesl");
        app.add_plugins((
            ExtractComponentPlugin::<WorldColor>::default(),
            ExtractComponentPlugin::<WorldColorLuts>::default(),
            UniformComponentPlugin::<WorldColor>::default(),
        ));
        if let Some(render_app) = app.get_sub_app_mut(RenderApp) {
            render_app
                .add_systems(RenderStartup, init_world_color)
                .add_systems(
                    Render,
                    prepare_world_color.in_set(RenderSystems::PrepareBindGroups),
                )
                .add_systems(
                    Core3d,
                    render_world_color
                        .in_set(Core3dSystems::PostProcess)
                        .before(tonemapping),
                );
        }
    }
}

#[derive(Clone, Copy)]
struct BloomPipelines {
    downsample_scene: CachedRenderPipelineId,
    downsample_mip: CachedRenderPipelineId,
    bright_pass: CachedRenderPipelineId,
    blur_horizontal: CachedRenderPipelineId,
    blur_vertical: CachedRenderPipelineId,
    accumulate: CachedRenderPipelineId,
}

#[derive(Resource)]
struct WorldColorPipeline {
    world_shader: Handle<Shader>,
    bloom_shader: Handle<Shader>,
    scatter_shader: Handle<Shader>,
    scatter_mask_shader: Handle<Shader>,
    world_layout: BindGroupLayoutDescriptor,
    bloom_layout: BindGroupLayoutDescriptor,
    scatter_layout: BindGroupLayoutDescriptor,
    scatter_mask_layouts: [BindGroupLayoutDescriptor; 2],
    sampler: Sampler,
    zero_view: TextureView,
    world_variants: HashMap<TextureFormat, CachedRenderPipelineId>,
    fxaa_variants: HashMap<TextureFormat, CachedRenderPipelineId>,
    scatter_comp_variants: HashMap<TextureFormat, CachedRenderPipelineId>,
    scatter_ray_pipeline: Option<CachedRenderPipelineId>,
    scatter_mask_variants: [Option<CachedRenderPipelineId>; 2],
    bloom_pipelines: Option<BloomPipelines>,
    /// Persistent per-camera intermediate textures (survive temporary render-world view despawns).
    targets: HashMap<MainEntity, PostProcessTargets>,
}

struct CachedBloomBindGroups {
    buffer_ids: (BufferId, BufferId),
    ds_quarter: BindGroup,
    bright: BindGroup,
    ds_mip: [BindGroup; BLOOM_PYRAMID_LEVELS - 1],
    blur_h: [BindGroup; BLOOM_PYRAMID_LEVELS],
    blur_v: [BindGroup; BLOOM_PYRAMID_LEVELS],
    acc: BindGroup,
}

/// Reusable intermediate render targets sized to the camera's `ViewTarget`.
struct PostProcessTargets {
    size: UVec2,
    half: TextureView,
    quarter_raw: TextureView,
    bloom_a: [TextureView; BLOOM_PYRAMID_LEVELS],
    bloom_b: [TextureView; BLOOM_PYRAMID_LEVELS],
    bloom_acc: TextureView,
    scatter_mask: TextureView,
    scatter_out: TextureView,
    bloom_bg_cache: Option<CachedBloomBindGroups>,
}

fn create_hdr_view(device: &RenderDevice, label: &'static str, width: u32, height: u32) -> TextureView {
    let texture = device.create_texture(&TextureDescriptor {
        label: Some(label),
        size: Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: INTERMEDIATE_HDR_FORMAT,
        usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });
    texture.create_view(&TextureViewDescriptor::default())
}

impl PostProcessTargets {
    fn new(device: &RenderDevice, size: UVec2) -> Self {
        let half_w = (size.x / 2).max(1);
        let half_h = (size.y / 2).max(1);
        let quarter_w = (size.x / 4).max(1);
        let quarter_h = (size.y / 4).max(1);
        Self {
            size,
            half: create_hdr_view(device, "ws_post_half", half_w, half_h),
            quarter_raw: create_hdr_view(device, "ws_post_quarter_raw", quarter_w, quarter_h),
            bloom_a: std::array::from_fn(|level| {
                let shift = (level + 2) as u32;
                create_hdr_view(
                    device,
                    "ws_bloom_pyramid_a",
                    (size.x >> shift).max(1),
                    (size.y >> shift).max(1),
                )
            }),
            bloom_b: std::array::from_fn(|level| {
                let shift = (level + 2) as u32;
                create_hdr_view(
                    device,
                    "ws_bloom_pyramid_b",
                    (size.x >> shift).max(1),
                    (size.y >> shift).max(1),
                )
            }),
            bloom_acc: create_hdr_view(device, "ws_bloom_acc", quarter_w, quarter_h),
            scatter_mask: create_hdr_view(device, "ws_scatter_mask", quarter_w, quarter_h),
            scatter_out: create_hdr_view(device, "ws_scatter_out", quarter_w, quarter_h),
            bloom_bg_cache: None,
        }
    }

    fn ensure_bloom_bind_groups(
        &mut self,
        device: &RenderDevice,
        bloom_layout: &BindGroupLayout,
        zero_view: &TextureView,
        sampler: &Sampler,
        view_binding: &BindingResource,
        uniform_binding: &BindingResource,
        buffer_ids: (BufferId, BufferId),
    ) -> &CachedBloomBindGroups {
        let needs_rebuild = self
            .bloom_bg_cache
            .as_ref()
            .is_none_or(|c| c.buffer_ids != buffer_ids);
        if needs_rebuild {
            let single = |label: &'static str, src: &TextureView| {
                device.create_bind_group(
                    label,
                    bloom_layout,
                    &BindGroupEntries::sequential((
                        src,
                        zero_view,
                        zero_view,
                        zero_view,
                        zero_view,
                        sampler,
                        view_binding.clone(),
                        uniform_binding.clone(),
                    )),
                )
            };
            let ds_quarter = single("ws_ds_quarter_bg", &self.half);
            let bright = single("ws_bright_bg", &self.quarter_raw);
            let ds_mip = std::array::from_fn(|i| single("ws_ds_mip_bg", &self.bloom_a[i]));
            let blur_h = std::array::from_fn(|i| single("ws_blur_h_bg", &self.bloom_a[i]));
            let blur_v = std::array::from_fn(|i| single("ws_blur_v_bg", &self.bloom_b[i]));
            let acc = device.create_bind_group(
                "ws_acc_ps_bg",
                bloom_layout,
                &BindGroupEntries::sequential((
                    &self.bloom_a[0],
                    &self.bloom_a[1],
                    &self.bloom_a[2],
                    &self.bloom_a[3],
                    &self.bloom_a[4],
                    sampler,
                    view_binding.clone(),
                    uniform_binding.clone(),
                )),
            );
            self.bloom_bg_cache = Some(CachedBloomBindGroups {
                buffer_ids,
                ds_quarter,
                bright,
                ds_mip,
                blur_h,
                blur_v,
                acc,
            });
        }
        self.bloom_bg_cache.as_ref().unwrap()
    }
}

fn init_world_color(
    mut commands: Commands,
    assets: Res<AssetServer>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
) {
    let tex2d = || texture_2d(TextureSampleType::Float { filterable: true });
    let volume = || BindingType::Texture {
        sample_type: TextureSampleType::Float { filterable: true },
        view_dimension: TextureViewDimension::D3,
        multisampled: false,
    };

    let world_layout = BindGroupLayoutDescriptor::new(
        "ws_world_ps_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                tex2d(),
                tex2d(),
                sampler(SamplerBindingType::Filtering),
                uniform_buffer::<ViewUniform>(true),
                uniform_buffer::<WorldColor>(true),
                volume(),
                volume(),
                volume(),
                volume(),
            ),
        ),
    );

    let bloom_layout = BindGroupLayoutDescriptor::new(
        "ws_bloom_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                tex2d(),
                tex2d(),
                tex2d(),
                tex2d(),
                tex2d(),
                sampler(SamplerBindingType::Filtering),
                uniform_buffer::<ViewUniform>(true),
                uniform_buffer::<WorldColor>(true),
            ),
        ),
    );

    let scatter_layout = BindGroupLayoutDescriptor::new(
        "ws_scatter_layout",
        &BindGroupLayoutEntries::sequential(
            ShaderStages::FRAGMENT,
            (
                tex2d(),
                tex2d(),
                sampler(SamplerBindingType::Filtering),
                uniform_buffer::<ViewUniform>(true),
                uniform_buffer::<WorldColor>(true),
            ),
        ),
    );

    let scatter_mask_layouts = [false, true].map(|multisampled| {
        BindGroupLayoutDescriptor::new(
            if multisampled {
                "ws_scatter_mask_msaa_layout"
            } else {
                "ws_scatter_mask_layout"
            },
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (
                    BindingType::Texture {
                        sample_type: TextureSampleType::Depth,
                        view_dimension: TextureViewDimension::D2,
                        multisampled,
                    },
                    tex2d(),
                    sampler(SamplerBindingType::Filtering),
                    uniform_buffer::<ViewUniform>(true),
                    uniform_buffer::<WorldColor>(true),
                ),
            ),
        )
    });

    let sampler = device.create_sampler(&SamplerDescriptor {
        label: Some("ws_post_linear_sampler"),
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        ..default()
    });

    let zero_tex = device.create_texture(&TextureDescriptor {
        label: Some("ws_post_zero_1x1"),
        size: Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: INTERMEDIATE_HDR_FORMAT,
        usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        zero_tex.as_image_copy(),
        &[0u8; 8],
        TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(8),
            rows_per_image: Some(1),
        },
        Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    let zero_view = zero_tex.create_view(&TextureViewDescriptor::default());

    commands.insert_resource(WorldColorPipeline {
        world_shader: assets.load("embedded://ParaWorldEditor/world_color.wesl"),
        bloom_shader: assets.load("embedded://ParaWorldEditor/post_bloom.wesl"),
        scatter_shader: assets.load("embedded://ParaWorldEditor/post_scatter.wesl"),
        scatter_mask_shader: assets.load("embedded://ParaWorldEditor/post_scatter_mask.wesl"),
        world_layout,
        bloom_layout,
        scatter_layout,
        scatter_mask_layouts,
        sampler,
        zero_view,
        world_variants: default(),
        fxaa_variants: default(),
        scatter_comp_variants: default(),
        scatter_ray_pipeline: None,
        scatter_mask_variants: [None, None],
        bloom_pipelines: None,
        targets: default(),
    });
}

fn queue_fullscreen_pipeline(
    cache: &PipelineCache,
    fullscreen: &FullscreenShader,
    label: &'static str,
    layout: BindGroupLayoutDescriptor,
    shader: Handle<Shader>,
    entry_point: &'static str,
    format: TextureFormat,
    shader_defs: Vec<bevy::shader::ShaderDefVal>,
) -> CachedRenderPipelineId {
    cache.queue_render_pipeline(RenderPipelineDescriptor {
        label: Some(label.into()),
        vertex: fullscreen.to_vertex_state(),
        layout: vec![layout],
        fragment: Some(FragmentState {
            shader,
            entry_point: Some(entry_point.into()),
            shader_defs,
            targets: vec![Some(ColorTargetState {
                format,
                blend: None,
                write_mask: ColorWrites::ALL,
            })],
            ..default()
        }),
        ..default()
    })
}

fn prepare_world_color(
    views: Query<(&ExtractedView, &ViewTarget, &WorldColor, Option<&Msaa>)>,
    mut pipeline: ResMut<WorldColorPipeline>,
    uniforms: Res<ComponentUniforms<WorldColor>>,
    view_uniforms: Res<ViewUniforms>,
    fullscreen: Res<FullscreenShader>,
    cache: Res<PipelineCache>,
    device: Res<RenderDevice>,
) {
    let uniform_pair = uniforms
        .uniforms()
        .buffer()
        .zip(view_uniforms.uniforms.buffer())
        .map(|(u, v)| (v.id(), u.id()))
        .zip(
            uniforms
                .uniforms()
                .binding()
                .zip(view_uniforms.uniforms.binding()),
        );

    let mut active_entities = Vec::new();
    for (extracted_view, target, params, msaa) in &views {
        let main_entity = extracted_view.retained_view_entity.main_entity;
        active_entities.push(main_entity);
        if !params.any_active() {
            continue;
        }
        let format = target.main_texture_format();
        let extent = target.main_texture().size();
        let size = UVec2::new(extent.width.max(1), extent.height.max(1));

        if params.bloom_active() || params.scatter_active() {
            let needs_alloc = pipeline
                .targets
                .get(&main_entity)
                .is_none_or(|t| t.size != size);
            if needs_alloc {
                pipeline
                    .targets
                    .insert(main_entity, PostProcessTargets::new(&device, size));
            }
            if params.bloom_active()
                && let Some((buffer_ids, (uniform_binding, view_binding))) = &uniform_pair
            {
                let bloom_layout = cache.get_bind_group_layout(&pipeline.bloom_layout);
                let WorldColorPipeline {
                    zero_view,
                    sampler,
                    targets,
                    ..
                } = &mut *pipeline;
                if let Some(target_set) = targets.get_mut(&main_entity) {
                    target_set.ensure_bloom_bind_groups(
                        &device,
                        &bloom_layout,
                        zero_view,
                        sampler,
                        view_binding,
                        uniform_binding,
                        *buffer_ids,
                    );
                }
            }
        }

        if params.bloom_active() && pipeline.bloom_pipelines.is_none() {
            let shader = pipeline.bloom_shader.clone();
            let layout = pipeline.bloom_layout.clone();
            pipeline.bloom_pipelines = Some(BloomPipelines {
                downsample_scene: queue_fullscreen_pipeline(
                    &cache,
                    &fullscreen,
                    "ws_downsample_scene",
                    layout.clone(),
                    shader.clone(),
                    "downsample_scene",
                    INTERMEDIATE_HDR_FORMAT,
                    vec![],
                ),
                downsample_mip: queue_fullscreen_pipeline(
                    &cache,
                    &fullscreen,
                    "ws_downsample_mip",
                    layout.clone(),
                    shader.clone(),
                    "downsample_mip",
                    INTERMEDIATE_HDR_FORMAT,
                    vec![],
                ),
                bright_pass: queue_fullscreen_pipeline(
                    &cache,
                    &fullscreen,
                    "ws_bright_pass",
                    layout.clone(),
                    shader.clone(),
                    "bright_pass",
                    INTERMEDIATE_HDR_FORMAT,
                    vec![],
                ),
                blur_horizontal: queue_fullscreen_pipeline(
                    &cache,
                    &fullscreen,
                    "ws_gaussian_blur_h",
                    layout.clone(),
                    shader.clone(),
                    "blur_horizontal",
                    INTERMEDIATE_HDR_FORMAT,
                    vec![],
                ),
                blur_vertical: queue_fullscreen_pipeline(
                    &cache,
                    &fullscreen,
                    "ws_gaussian_blur_v",
                    layout.clone(),
                    shader.clone(),
                    "blur_vertical",
                    INTERMEDIATE_HDR_FORMAT,
                    vec![],
                ),
                accumulate: queue_fullscreen_pipeline(
                    &cache,
                    &fullscreen,
                    "ws_acc_ps",
                    layout,
                    shader,
                    "accumulate_bloom",
                    INTERMEDIATE_HDR_FORMAT,
                    vec![],
                ),
            });
        }

        if params.scatter_active() {
            let multisampled = msaa.is_some_and(|m| m.samples() > 1);
            let slot = usize::from(multisampled);
            if pipeline.scatter_mask_variants[slot].is_none() {
                let layout = pipeline.scatter_mask_layouts[slot].clone();
                let shader = pipeline.scatter_mask_shader.clone();
                pipeline.scatter_mask_variants[slot] = Some(queue_fullscreen_pipeline(
                    &cache,
                    &fullscreen,
                    "ws_scatter_mask",
                    layout,
                    shader,
                    "fragment",
                    INTERMEDIATE_HDR_FORMAT,
                    if multisampled {
                        vec!["MULTISAMPLED".into()]
                    } else {
                        vec![]
                    },
                ));
            }
            if pipeline.scatter_ray_pipeline.is_none() {
                let layout = pipeline.scatter_layout.clone();
                let shader = pipeline.scatter_shader.clone();
                pipeline.scatter_ray_pipeline = Some(queue_fullscreen_pipeline(
                    &cache,
                    &fullscreen,
                    "ws_scatter_ps",
                    layout,
                    shader,
                    "scatter_raymarch",
                    INTERMEDIATE_HDR_FORMAT,
                    vec![],
                ));
            }
            let scatter_layout = pipeline.scatter_layout.clone();
            let scatter_shader = pipeline.scatter_shader.clone();
            pipeline
                .scatter_comp_variants
                .entry(format)
                .or_insert_with(|| {
                    queue_fullscreen_pipeline(
                        &cache,
                        &fullscreen,
                        "ws_scatter_composite",
                        scatter_layout,
                        scatter_shader,
                        "scatter_composite",
                        format,
                        vec![],
                    )
                });
        }

        if params.grading_non_identity() || params.bloom_active() {
            let world_layout = pipeline.world_layout.clone();
            let world_shader = pipeline.world_shader.clone();
            pipeline.world_variants.entry(format).or_insert_with(|| {
                queue_fullscreen_pipeline(
                    &cache,
                    &fullscreen,
                    "ws_world_ps",
                    world_layout,
                    world_shader,
                    "world_ps",
                    format,
                    vec![],
                )
            });
        }

        if params.fxaa_active() {
            let world_layout = pipeline.world_layout.clone();
            let world_shader = pipeline.world_shader.clone();
            pipeline.fxaa_variants.entry(format).or_insert_with(|| {
                queue_fullscreen_pipeline(
                    &cache,
                    &fullscreen,
                    "ws_fxaa_ps",
                    world_layout,
                    world_shader,
                    "fxaa_ps",
                    format,
                    vec![],
                )
            });
        }
    }
    pipeline
        .targets
        .retain(|entity, _| active_entities.contains(entity));
}

fn draw_fullscreen(
    ctx: &mut RenderContext,
    label: &'static str,
    destination: &TextureView,
    pipeline: &bevy::render::render_resource::RenderPipeline,
    bind_group: &bevy::render::render_resource::BindGroup,
    offsets: &[u32],
) {
    let mut pass = ctx.command_encoder().begin_render_pass(&RenderPassDescriptor {
        label: Some(label),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: destination,
            resolve_target: None,
            depth_slice: None,
            ops: Operations {
                load: LoadOp::Clear(LinearRgba::NONE.into()),
                store: StoreOp::Store,
            },
        })],
        ..default()
    });
    pass.set_pipeline(pipeline);
    pass.set_bind_group(0, bind_group, offsets);
    pass.draw(0..3, 0..1);
}

fn render_world_color(
    view: ViewQuery<(
        &ExtractedView,
        &ViewTarget,
        &WorldColor,
        &WorldColorLuts,
        &DynamicUniformIndex<WorldColor>,
        &ViewUniformOffset,
        Option<&ViewDepthStencilTexture>,
        Option<&Msaa>,
    )>,
    pipeline: Res<WorldColorPipeline>,
    cache: Res<PipelineCache>,
    uniforms: Res<ComponentUniforms<WorldColor>>,
    view_uniforms: Res<ViewUniforms>,
    images: Res<RenderAssets<GpuImage>>,
    fallback: Res<FallbackImage>,
    mut ctx: RenderContext,
) {
    let (extracted_view, target, params, luts, offset, view_offset, depth_opt, msaa_opt) =
        view.into_inner();
    if !params.any_active() {
        return;
    }
    let targets_opt = pipeline
        .targets
        .get(&extracted_view.retained_view_entity.main_entity);
    let (Some(uniform), Some(view_binding)) =
        (uniforms.uniforms().binding(), view_uniforms.uniforms.binding())
    else {
        return;
    };
    let dynamic_offsets = [view_offset.offset, offset.index()];
    let format = target.main_texture_format();

    // 1. Light Shafts / God Rays (`scatterPS`, frame + 0x8E0)
    if params.scatter_active()
        && let (Some(targets), Some(depth)) = (targets_opt, depth_opt)
        && let Some(depth_view) = depth.attachment.depth_stencil_views().depth_only_view()
    {
        let multisampled = msaa_opt.is_some_and(|m| m.samples() > 1);
        let slot = usize::from(multisampled);
        if let (Some(mask_id), Some(ray_id), Some(comp_id)) = (
            pipeline.scatter_mask_variants[slot],
            pipeline.scatter_ray_pipeline,
            pipeline.scatter_comp_variants.get(&format).copied(),
        ) && let (Some(mask_pipe), Some(ray_pipe), Some(comp_pipe)) = (
            cache.get_render_pipeline(mask_id),
            cache.get_render_pipeline(ray_id),
            cache.get_render_pipeline(comp_id),
        ) {
            let mask_layout = cache.get_bind_group_layout(&pipeline.scatter_mask_layouts[slot]);
            let scatter_layout = cache.get_bind_group_layout(&pipeline.scatter_layout);
            let scene_view = target.main_texture_view();

            let mask_bg = ctx.render_device().create_bind_group(
                "ws_scatter_mask_bg",
                &mask_layout,
                &BindGroupEntries::sequential((
                    depth_view,
                    scene_view,
                    &pipeline.sampler,
                    view_binding.clone(),
                    uniform.clone(),
                )),
            );
            draw_fullscreen(
                &mut ctx,
                "ws_scatter_mask",
                &targets.scatter_mask,
                mask_pipe,
                &mask_bg,
                &dynamic_offsets,
            );

            let ray_bg = ctx.render_device().create_bind_group(
                "ws_scatter_ray_bg",
                &scatter_layout,
                &BindGroupEntries::sequential((
                    &targets.scatter_mask,
                    scene_view,
                    &pipeline.sampler,
                    view_binding.clone(),
                    uniform.clone(),
                )),
            );
            draw_fullscreen(
                &mut ctx,
                "ws_scatter_ps",
                &targets.scatter_out,
                ray_pipe,
                &ray_bg,
                &dynamic_offsets,
            );

            let write = target.post_process_write();
            let comp_bg = ctx.render_device().create_bind_group(
                "ws_scatter_comp_bg",
                &scatter_layout,
                &BindGroupEntries::sequential((
                    write.source,
                    &targets.scatter_out,
                    &pipeline.sampler,
                    view_binding.clone(),
                    uniform.clone(),
                )),
            );
            draw_fullscreen(
                &mut ctx,
                "ws_scatter_composite",
                write.destination,
                comp_pipe,
                &comp_bg,
                &dynamic_offsets,
            );
        }
    }

    // 2. HDR Bloom pyramid (`Downsample1_2PS` -> `BrightPassPS` -> 5-level `GaussianBlurPS` -> `AccPS`)
    let mut bloom_ran = false;
    if params.bloom_active()
        && let (Some(targets), Some(bp)) = (targets_opt, pipeline.bloom_pipelines)
        && let Some(cached_bg) = &targets.bloom_bg_cache
        && let (
            Some(ds_scene_pipe),
            Some(ds_mip_pipe),
            Some(bright_pipe),
            Some(blur_h_pipe),
            Some(blur_v_pipe),
            Some(acc_pipe),
        ) = (
            cache.get_render_pipeline(bp.downsample_scene),
            cache.get_render_pipeline(bp.downsample_mip),
            cache.get_render_pipeline(bp.bright_pass),
            cache.get_render_pipeline(bp.blur_horizontal),
            cache.get_render_pipeline(bp.blur_vertical),
            cache.get_render_pipeline(bp.accumulate),
        )
    {
        let bloom_layout = cache.get_bind_group_layout(&pipeline.bloom_layout);
        let z = &pipeline.zero_view;
        let bg_half = ctx.render_device().create_bind_group(
            "ws_ds_half_bg",
            &bloom_layout,
            &BindGroupEntries::sequential((
                target.main_texture_view(),
                z,
                z,
                z,
                z,
                &pipeline.sampler,
                view_binding.clone(),
                uniform.clone(),
            )),
        );

        // Full -> 1/2 -> 1/4 -> BrightPassPS
        draw_fullscreen(&mut ctx, "ws_downsample_half", &targets.half, ds_scene_pipe, &bg_half, &dynamic_offsets);
        draw_fullscreen(
            &mut ctx,
            "ws_downsample_quarter",
            &targets.quarter_raw,
            ds_mip_pipe,
            &cached_bg.ds_quarter,
            &dynamic_offsets,
        );
        draw_fullscreen(
            &mut ctx,
            "ws_bright_pass",
            &targets.bloom_a[0],
            bright_pipe,
            &cached_bg.bright,
            &dynamic_offsets,
        );

        // 5 mip levels (1/4, 1/8, 1/16, 1/32, 1/64) of 13-tap horizontal + vertical GaussianBlurPS
        for level in 0..BLOOM_PYRAMID_LEVELS {
            if level > 0 {
                draw_fullscreen(
                    &mut ctx,
                    "ws_downsample_mip",
                    &targets.bloom_a[level],
                    ds_mip_pipe,
                    &cached_bg.ds_mip[level - 1],
                    &dynamic_offsets,
                );
            }
            draw_fullscreen(
                &mut ctx,
                "ws_gaussian_blur_h",
                &targets.bloom_b[level],
                blur_h_pipe,
                &cached_bg.blur_h[level],
                &dynamic_offsets,
            );
            draw_fullscreen(
                &mut ctx,
                "ws_gaussian_blur_v",
                &targets.bloom_a[level],
                blur_v_pipe,
                &cached_bg.blur_v[level],
                &dynamic_offsets,
            );
        }

        // AccPS into quarter-res accumulated bloom buffer
        draw_fullscreen(
            &mut ctx,
            "ws_acc_ps",
            &targets.bloom_acc,
            acc_pipe,
            &cached_bg.acc,
            &dynamic_offsets,
        );
        bloom_ran = true;
    }

    let volumes = luts.0.each_ref().map(|handle| {
        &handle
            .as_ref()
            .and_then(|image| images.get(image))
            .unwrap_or(&fallback.d3)
            .texture_view
    });

    // 3. Color Correction & Bloom Composition (`WorldPS`, frame + 0x8D8)
    if params.grading_non_identity() || bloom_ran {
        if let Some(world_id) = pipeline.world_variants.get(&format)
            && let Some(world_pipe) = cache.get_render_pipeline(*world_id)
        {
            let bloom_view = if bloom_ran
                && let Some(targets) = targets_opt
            {
                &targets.bloom_acc
            } else {
                &pipeline.zero_view
            };
            let write = target.post_process_write();
            let world_bg = ctx.render_device().create_bind_group(
                "ws_world_ps_bg",
                &cache.get_bind_group_layout(&pipeline.world_layout),
                &BindGroupEntries::sequential((
                    write.source,
                    bloom_view,
                    &pipeline.sampler,
                    view_binding.clone(),
                    uniform.clone(),
                    volumes[0],
                    volumes[1],
                    volumes[2],
                    volumes[3],
                )),
            );
            draw_fullscreen(
                &mut ctx,
                "ws_world_ps",
                write.destination,
                world_pipe,
                &world_bg,
                &dynamic_offsets,
            );
        }
    }

    // 4. Screen-Space Antialiasing (`FxaaPS`, frame + 0x8E8)
    if params.fxaa_active()
        && let Some(fxaa_id) = pipeline.fxaa_variants.get(&format)
        && let Some(fxaa_pipe) = cache.get_render_pipeline(*fxaa_id)
    {
        let write = target.post_process_write();
        let fxaa_bg = ctx.render_device().create_bind_group(
            "ws_fxaa_ps_bg",
            &cache.get_bind_group_layout(&pipeline.world_layout),
            &BindGroupEntries::sequential((
                write.source,
                &pipeline.zero_view,
                &pipeline.sampler,
                view_binding,
                uniform,
                volumes[0],
                volumes[1],
                volumes[2],
                volumes[3],
            )),
        );
        draw_fullscreen(
            &mut ctx,
            "ws_fxaa_ps",
            write.destination,
            fxaa_pipe,
            &fxaa_bg,
            &dynamic_offsets,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CPU reference of WildStar's BrightPassPS (SM4 program 3).
    fn eval_bright_pass(rgb: Vec3, bloom_bright: f32, bloom_exp: f32) -> Vec3 {
        let clamped = rgb.clamp(Vec3::ZERO, Vec3::splat(4.0));
        let extracted = if (bloom_exp - 1.0).abs() > 1e-5 {
            (clamped * 0.25).abs().powf(bloom_exp) * 4.0 - Vec3::splat(bloom_bright)
        } else {
            clamped - Vec3::splat(bloom_bright)
        }
        .max(Vec3::ZERO);
        let m = extracted.max_element().max(1.0).min(4.0);
        (extracted / m).clamp(Vec3::ZERO, Vec3::ONE)
    }

    /// CPU reference of WildStar's WorldPS (SM4 program 0/1) before 3D LUT.
    fn eval_world_ps_no_lut(scene: Vec3, bloom: Vec3, screen: &ScreenColor) -> Vec3 {
        let graded_input = scene.abs().powf(screen.controls.w) + bloom;
        let grey = graded_input.dot(Vec3::new(0.2125, 0.7154, 0.0721)) * screen.sepia.truncate();
        let saturated = grey + (graded_input - grey) * screen.controls.x;
        let pivot = screen.sepia.truncate() * screen.sepia.w;
        (pivot + (saturated - pivot) * screen.controls.y) * screen.controls.z
    }

    #[test]
    fn screen_track_parses_everstar_no_lut_and_empty_track_defaults() {
        // Everstar_Main_005.sky authored Screen keyframe (no 0x4B0 LUT reference).
        let everstar_key = [
            0.5, 0.5, 0.5, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.09, 0.0, 0.0, 0.0, 0.0, 0.0, 1.046875,
            0.203125, 0.46875, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        ];
        let parsed = ScreenColor::from_track(&everstar_key).expect("valid Everstar Screen key");
        assert_eq!(parsed.sepia, Vec4::new(0.5, 0.5, 0.5, 1.0));
        assert_eq!(parsed.controls, Vec4::new(1.0, 1.0, 1.0, 1.09));
        assert_eq!(parsed.bloom, Vec4::new(1.046875, 0.203125, 0.46875, 1.0));
        assert_eq!(parsed.scatter, Vec4::new(1.0, 0.0, 0.0, 0.0));

        // Everstar has no LUT and scatter Weight/Exposure/Alpha == 0, so Bloom + WorldPS + FXAA run, scatter skips.
        let wc = WorldColor {
            screen: parsed,
            lut_weights: Vec4::ZERO,
            to_sun: Vec4::new(0.0, 1.0, 0.0, 1.0),
            flags: UVec4::ONE,
        };
        assert!(wc.bloom_active());
        assert!(wc.grading_non_identity());
        assert!(!wc.scatter_active());
        assert!(wc.fxaa_active());

        // Empty Screen track defaults match the client (BloomBright=1.3, BloomAdd=1.0, BloomExp=1.0).
        let empty = ScreenColor::default();
        assert_eq!(empty.bloom, Vec4::new(1.3, 1.0, 1.0, 1.0));
        assert_eq!(empty.scatter, Vec4::ZERO);
    }

    #[test]
    fn bright_pass_matches_everstar_and_arcterra_exponent_curves() {
        // Everstar: BloomBright = 1.046875, BloomExp = 0.46875 -> dark terrain (0.18) stays 0, bright sky (1.2) blooms.
        let dark = eval_bright_pass(Vec3::splat(0.18), 1.046875, 0.46875);
        assert_eq!(dark, Vec3::ZERO);
        let sky = eval_bright_pass(Vec3::splat(1.2), 1.046875, 0.46875);
        assert!(sky.x > 0.9 && sky.x <= 1.0);

        // Arcterra: BloomBright = 0.21875, BloomExp = 1.40625 -> midtones (0.45) stay 0, snow/ice (1.2) blooms.
        let mid = eval_bright_pass(Vec3::splat(0.45), 0.21875, 1.40625);
        assert_eq!(mid, Vec3::ZERO);
        let ice = eval_bright_pass(Vec3::new(0.6, 1.1, 1.4), 0.21875, 1.40625);
        assert!(ice.z > ice.y && ice.y > 0.0 && ice.z <= 1.0);
    }

    #[test]
    fn gaussian_13_tap_bilinear_weights_match_native_sigma_and_normalize_to_one() {
        let sigma: f64 = 13.0 / 6.0;
        let g = |x: f64| (-0.5 * (x / sigma).powi(2)).exp();
        let sum = g(0.0) + 2.0 * (1..=6).map(|i| g(f64::from(i))).sum::<f64>();
        let w0 = (g(0.0) / sum) as f32;
        let w12 = ((g(1.0) + g(2.0)) / sum) as f32;
        let w34 = ((g(3.0) + g(4.0)) / sum) as f32;
        let w56 = ((g(5.0) + g(6.0)) / sum) as f32;
        let o12 = (1.0 + g(2.0) / (g(1.0) + g(2.0))) as f32;
        let o34 = (3.0 + g(4.0) / (g(3.0) + g(4.0))) as f32;
        let o56 = (5.0 + g(6.0) / (g(5.0) + g(6.0))) as f32;

        assert!((w0 - 0.18458359).abs() < 1e-6);
        assert!((w12 - 0.28648485).abs() < 1e-6);
        assert!((w34 - 0.10435718).abs() < 1e-6);
        assert!((w56 - 0.01686617).abs() < 1e-6);
        assert!((o12 - 1.42079112).abs() < 1e-6);
        assert!((o34 - 3.32178906).abs() < 1e-6);
        assert!((o56 - 5.23656633).abs() < 1e-6);
        assert!((w0 + 2.0 * (w12 + w34 + w56) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn world_ps_adds_bloom_after_scene_gamma_and_pivots_around_sepia() {
        let screen = ScreenColor {
            sepia: Vec4::new(0.5, 0.5, 0.5, 1.0),
            controls: Vec4::new(0.0, 2.0, 0.5, 2.0), // desaturate to sepia, 2x contrast around 0.5, 0.5x brightness, gamma 2
            ..Default::default()
        };
        // scene = 0.5 -> 0.5^2 = 0.25, + bloom 0.25 = 0.50 -> luma = 0.50 -> grey = 0.25 -> pivot 0.5 + (0.25 - 0.5)*2 = 0.0
        let out = eval_world_ps_no_lut(Vec3::splat(0.5), Vec3::splat(0.25), &screen);
        assert!(out.length() < 1e-5);
    }
}
