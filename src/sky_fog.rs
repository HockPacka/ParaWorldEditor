use bevy::asset::embedded_asset;
use bevy::camera::{MainPassResolutionOverride, Viewport};
use bevy::core_pipeline::{
    core_3d::{main_opaque_pass_3d, main_transparent_pass_3d},
    Core3d, FullscreenShader,
};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::render::{
    camera::ExtractedCamera,
    extract_component::{
        ComponentUniforms, DynamicUniformIndex, ExtractComponent, ExtractComponentPlugin,
        UniformComponentPlugin,
    },
    render_resource::{
        binding_types::uniform_buffer, BindGroup, BindGroupEntries, BindGroupLayoutDescriptor,
        BindGroupLayoutEntries, BindingType, BlendState, CachedRenderPipelineId, ColorTargetState,
        ColorWrites, FragmentState, MultisampleState, PipelineCache, RenderPassDescriptor,
        RenderPipelineDescriptor, ShaderStages, ShaderType, TextureFormat, TextureSampleType, TextureViewDimension,
    },
    renderer::{RenderContext, RenderDevice, ViewQuery},
    view::{Msaa, ViewDepthStencilTexture, ViewTarget, ViewUniform, ViewUniformOffset, ViewUniforms},
    Render, RenderApp, RenderStartup, RenderSystems,
};
use crate::sky_dome::{sky_band_heights, SkyGradient};

/// Parameters for the experimental scene and sky fog pass.
#[derive(Component, Clone, Debug, Default, PartialEq, ExtractComponent, ShaderType)]
#[extract_app(RenderApp)]
pub(super) struct SkyFog {
    color: Vec4,
    curve: Vec4,
    band_heights: [Vec4; 4],
    gradient: SkyGradient,
}

impl SkyFog {
    pub fn from_sky(
        color: Color,
        start: f32,
        end: f32,
        gradient: Option<&SkyGradient>,
        sky_fog: f32,
    ) -> Self {
        let opaque_curve = Self::opaque_curve(start, end);
        // The client packs the sky fog opacity into a UNORM8 vertex color.
        let sky_opacity = f32::from((sky_fog.clamp(0.0, 1.0) * 255.0).round() as u8) / 255.0;
        if opaque_curve.x == 0.0 && sky_opacity == 0.0 {
            return Self::default();
        }
        let color = color.to_linear();
        let heights = sky_band_heights();
        Self {
            color: Vec4::new(color.red, color.green, color.blue, 1.0),
            curve: Vec4::new(
                opaque_curve.x,
                opaque_curve.y,
                u32::from(gradient.is_some()) as f32,
                sky_opacity,
            ),
            band_heights: std::array::from_fn(|i| {
                let h = &heights[i * 4..][..4];
                Vec4::new(h[0], h[1], h[2], h[3])
            }),
            gradient: gradient.cloned().unwrap_or_default(),
        }
    }

    fn opaque_curve(start: f32, end: f32) -> Vec2 {
        let midpoint = f64::from(start) * 0.5 + f64::from(end) * 0.5;
        if !midpoint.is_finite() || midpoint == 0.0 || end <= start || end <= 0.0 {
            return Vec2::ZERO;
        }

        // The client packs FogPS CB1[1].xy from FogStart and FogEnd.
        let coefficient = -midpoint.recip().powi(2);
        let normalization = (coefficient * f64::from(end).powi(2) * std::f64::consts::LN_2)
            .exp_m1()
            .recip();
        let curve = Vec2::new(coefficient as f32, normalization as f32);
        if curve.is_finite() { curve } else { Vec2::ZERO }
    }

    fn is_active(&self) -> bool {
        self.curve.x != 0.0 || self.curve.w > 0.0
    }
}

pub(super) struct SkyFogPlugin;

impl Plugin for SkyFogPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "sky_fog.wesl");
        app.add_plugins((
            ExtractComponentPlugin::<SkyFog>::default(),
            UniformComponentPlugin::<SkyFog>::default(),
        ));
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else { return };
        render_app
            .add_systems(RenderStartup, init_sky_fog)
            .add_systems(Render, prepare_sky_fog.in_set(RenderSystems::PrepareBindGroups))
            .add_systems(Core3d, render_sky_fog.after(main_opaque_pass_3d).before(main_transparent_pass_3d));
    }
}

#[derive(Resource)]
struct SkyFogPipelines {
    shader: Handle<Shader>,
    layouts: [BindGroupLayoutDescriptor; 2],
    variants: HashMap<(TextureFormat, u32), CachedRenderPipelineId>,
}

#[derive(Component)]
struct SkyFogDraw {
    bind_group: BindGroup,
    pipeline: CachedRenderPipelineId,
}

fn init_sky_fog(mut commands: Commands, assets: Res<AssetServer>) {
    let layouts = [false, true].map(|multisampled| {
        BindGroupLayoutDescriptor::new(
            "sky_fog_layout",
            &BindGroupLayoutEntries::sequential(
                ShaderStages::FRAGMENT,
                (
                    BindingType::Texture {
                        sample_type: TextureSampleType::Depth,
                        view_dimension: TextureViewDimension::D2,
                        multisampled,
                    },
                    uniform_buffer::<ViewUniform>(true),
                    uniform_buffer::<SkyFog>(true),
                ),
            ),
        )
    });
    commands.insert_resource(SkyFogPipelines {
        shader: assets.load("embedded://ParaWorldEditor/sky_fog.wesl"),
        layouts,
        variants: default(),
    });
}

fn prepare_sky_fog(
    mut commands: Commands,
    views: Query<(Entity, &ViewTarget, &ViewDepthStencilTexture, &Msaa, &SkyFog)>,
    mut fog_pipelines: ResMut<SkyFogPipelines>,
    fog_uniforms: Res<ComponentUniforms<SkyFog>>,
    view_uniforms: Res<ViewUniforms>,
    fullscreen: Res<FullscreenShader>,
    cache: Res<PipelineCache>,
    device: Res<RenderDevice>,
) {
    let (Some(view_binding), Some(fog_binding)) =
        (view_uniforms.uniforms.binding(), fog_uniforms.uniforms().binding()) else { return };
    for (entity, target, depth, msaa, fog) in &views {
        if !fog.is_active() {
            commands.entity(entity).remove::<SkyFogDraw>();
            continue;
        }
        let Some(depth_view) = depth.attachment.depth_stencil_views().depth_only_view() else { continue };
        let key = (target.main_texture_format(), msaa.samples());
        let multisampled = key.1 > 1;
        let layout = fog_pipelines.layouts[usize::from(multisampled)].clone();
        let shader = fog_pipelines.shader.clone();
        let pipeline = *fog_pipelines.variants.entry(key).or_insert_with(|| {
            cache.queue_render_pipeline(RenderPipelineDescriptor {
                label: Some("sky_fog".into()),
                layout: vec![layout.clone()],
                vertex: fullscreen.to_vertex_state(),
                fragment: Some(FragmentState {
                    shader,
                    shader_defs: if multisampled { vec!["MULTISAMPLED".into()] } else { vec![] },
                    targets: vec![Some(ColorTargetState {
                        format: key.0,
                        blend: Some(BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: ColorWrites::COLOR,
                    })],
                    ..default()
                }),
                multisample: MultisampleState { count: key.1, ..default() },
                ..default()
            })
        });
        let bind_group = device.create_bind_group(
            "sky_fog_inputs",
            &cache.get_bind_group_layout(&layout),
            &BindGroupEntries::sequential((depth_view, view_binding.clone(), fog_binding.clone())),
        );
        commands.entity(entity).insert(SkyFogDraw { bind_group, pipeline });
    }
}

fn render_sky_fog(
    view: ViewQuery<(
        &SkyFogDraw,
        &SkyFog,
        &ExtractedCamera,
        &ViewTarget,
        &ViewUniformOffset,
        &DynamicUniformIndex<SkyFog>,
        Option<&MainPassResolutionOverride>,
    )>,
    cache: Res<PipelineCache>,
    mut context: RenderContext,
) {
    let (draw, fog, camera, target, view_uniform, fog_uniform, resolution_override) =
        view.into_inner();
    if !fog.is_active() { return }
    let Some(pipeline) = cache.get_render_pipeline(draw.pipeline) else { return };
    let attachments = [Some(target.get_color_attachment())];
    let mut pass = context.begin_tracked_render_pass(RenderPassDescriptor {
        label: Some("sky_fog"),
        color_attachments: &attachments,
        ..default()
    });
    if let Some(viewport) = Viewport::from_viewport_and_override(camera.viewport.as_ref(), resolution_override) {
        pass.set_camera_viewport(&viewport);
    }
    pass.set_render_pipeline(pipeline);
    pass.set_bind_group(0, &draw.bind_group, &[view_uniform.offset, fog_uniform.index()]);
    pass.draw(0..3, 0..1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whitevale_fog_curve_matches_native_constants_and_distance_response() {
        let fog = SkyFog::from_sky(Color::WHITE, 50.0, 700.0, None, 0.0);
        assert_eq!(fog.curve.x, -1.0 / (375.0_f32 * 375.0));
        assert!((fog.curve.y - (-1.0979)).abs() < 0.002);
        let amount = |d: f32| ((f32::exp2(fog.curve.x * d * (d + 1.0)) - 1.0) * fog.curve.y)
            .clamp(0.0, 1.0);
        assert_eq!(amount(0.0), 0.0);
        assert!(amount(350.0) > amount(50.0));
        assert_eq!(amount(700.0), 1.0);
        assert_eq!(SkyFog::from_sky(Color::WHITE, 700.0, 50.0, None, 0.0), SkyFog::default());
        assert_eq!(SkyFog::from_sky(Color::WHITE, -50.0, 50.0, None, 0.0), SkyFog::default());
        let mut gradient = SkyGradient::default();
        gradient.bands[12].w = 0.25;
        let directional = SkyFog::from_sky(Color::WHITE, 50.0, 700.0, Some(&gradient), 0.0);
        assert_eq!(directional.curve.z, 1.0);
        assert!(directional.band_heights[3].x.abs() < 1e-5);
        assert_eq!(directional.gradient.bands[12].w, 0.25);
    }

    #[test]
    fn sky_opacity_is_quantized_independently_of_the_distance_curve() {
        for (input, expected) in [(0.5, 128.0 / 255.0), (2.0, 1.0), (-0.5, 0.0), (f32::NAN, 0.0)] {
            let fog = SkyFog::from_sky(Color::WHITE, 50.0, 50.0, None, input);
            assert_eq!(fog.curve.truncate(), Vec3::ZERO);
            assert_eq!(fog.curve.w, expected);
            assert_eq!(fog.is_active(), expected > 0.0);
        }
    }
}
