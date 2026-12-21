//! Materials for M3 layers referenced directly by a SKY profile.

use bevy::asset::embedded_asset;
use bevy::mesh::MeshVertexBufferLayoutRef;
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, CompareFunction, RenderPipelineDescriptor, ShaderType,
    SpecializedMeshPipelineError,
};
use bevy::shader::ShaderRef;

use wildstar_formats::m3::{M3Blend, M3Material};

use crate::m3_layers::M3_LAYER_WEIGHTS;

pub(super) struct SkyModelPlugin;

impl Plugin for SkyModelPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "sky_model.wesl");
        app.add_plugins(MaterialPlugin::<SkyModelMaterial>::default());
    }
}

#[derive(Clone, Debug, ShaderType)]
struct SkyModelParams {
    tint: Vec4,
    layers: [Vec4; 4],
    enabled: Vec4,
    fallback_weights: Vec4,
    cutoff: f32,
    use_texture_alpha: u32,
}

#[derive(Asset, AsBindGroup, Clone, Debug, TypePath)]
pub(super) struct SkyModelMaterial {
    #[texture(0)]
    #[sampler(1)]
    texture0: Option<Handle<Image>>,
    #[uniform(2)]
    params: SkyModelParams,
    #[texture(3)]
    #[sampler(4)]
    texture1: Option<Handle<Image>>,
    #[texture(5)]
    #[sampler(6)]
    texture2: Option<Handle<Image>>,
    #[texture(7)]
    #[sampler(8)]
    texture3: Option<Handle<Image>>,
    blend: M3Blend,
    order: f32,
}

impl SkyModelMaterial {
    pub(super) fn new(
        desc: &M3Material,
        textures: [Option<Handle<Image>>; 4],
        order: usize,
        time_ms: u32,
    ) -> Self {
        let mut enabled = Vec4::from_array(
            textures
                .each_ref()
                .map(|texture| f32::from(texture.is_some())),
        );
        let first = textures.iter().position(Option::is_some).unwrap_or(0);
        // A truly untextured material uses the white fallback and its vertex color.
        // Empty slots in a textured material do not contribute a white surface.
        enabled[first] = 1.0;
        let mut fallback_weights = Vec4::ZERO;
        fallback_weights[first] = 1.0;
        let [texture0, texture1, texture2, texture3] = textures;
        let mut material = Self {
            texture0,
            texture1,
            texture2,
            texture3,
            params: SkyModelParams {
                tint: Vec4::ONE,
                layers: [Vec4::ONE; 4],
                enabled,
                fallback_weights,
                cutoff: if desc.blend == M3Blend::Cutout {
                    0.5
                } else {
                    0.0
                },
                use_texture_alpha: u32::from(matches!(
                    desc.blend,
                    M3Blend::Alpha | M3Blend::AlphaAdd | M3Blend::Multiply | M3Blend::Multiply2x
                )),
            },
            blend: desc.blend,
            order: order as f32 * 4.0,
        };
        material.sample_layers(desc, time_ms);
        material
    }

    pub(super) fn set_track_tint(&mut self, tint: Vec4) {
        self.params.tint = tint;
    }

    pub(super) fn sample_layers(&mut self, desc: &M3Material, time_ms: u32) {
        for (tint, layer) in self.params.layers.iter_mut().zip(&desc.layers) {
            let color = layer
                .color_mod_track
                .sample(time_ms, false)
                .map_or(Vec3::from_array(layer.color_mod), |value| {
                    Vec4::from_array(value).truncate()
                });
            let opacity = layer
                .opacity_track
                .sample(time_ms, false)
                .map_or(layer.opacity, |sample| sample[0]);
            *tint = color
                .clamp(Vec3::ZERO, Vec3::splat(64.0))
                .extend(opacity.clamp(0.0, 1.0));
        }
    }
}

impl Material for SkyModelMaterial {
    fn vertex_shader() -> ShaderRef {
        "embedded://ParaWorldEditor/sky_model.wesl".into()
    }

    fn fragment_shader() -> ShaderRef {
        Self::vertex_shader()
    }

    fn alpha_mode(&self) -> AlphaMode {
        match self.blend {
            M3Blend::Add | M3Blend::AlphaAdd => AlphaMode::Add,
            M3Blend::Multiply | M3Blend::Multiply2x => AlphaMode::Multiply,
            _ => AlphaMode::Blend,
        }
    }

    fn depth_bias(&self) -> f32 {
        // Transparent sort order, from the SKY layers to CloudSet and then scene meshes.
        -200_000.0 + self.order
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
            Mesh::ATTRIBUTE_COLOR.at_shader_location(2),
            M3_LAYER_WEIGHTS.at_shader_location(3),
        ])?];
        descriptor.primitive.cull_mode = None;
        if let Some(depth) = &mut descriptor.depth_stencil {
            depth.depth_compare = Some(CompareFunction::GreaterEqual);
            depth.depth_write_enabled = Some(false);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wildstar_formats::m3::{M3BoneTrack, M3MaterialLayer};

    #[test]
    fn sparse_sky_layers_keep_their_slot_and_sample_animated_tint() {
        let desc = M3Material {
            layers: vec![
                M3MaterialLayer::default(),
                M3MaterialLayer::default(),
                M3MaterialLayer {
                    color_texture: Some(0),
                    opacity_track: M3BoneTrack {
                        times_ms: vec![500, 1500],
                        values: vec![[0.0; 4], [1.0, 0.0, 0.0, 0.0]],
                    },
                    color_mod_track: M3BoneTrack {
                        times_ms: vec![500, 1500],
                        values: vec![[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0]],
                    },
                    ..default()
                },
            ],
            ..default()
        };
        let mut material =
            SkyModelMaterial::new(&desc, [None, None, Some(Handle::default()), None], 0, 0);
        material.sample_layers(&desc, 1000);
        assert_eq!(material.params.enabled, Vec4::Z);
        assert_eq!(material.params.fallback_weights, Vec4::Z);
        assert_eq!(material.params.layers[2], Vec4::new(0.5, 0.5, 0.0, 0.5));
    }
}
