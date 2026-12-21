//! Colour-layer composition for static M3 meshes. ModelVS forwards COLOR1 as
//! the four layer weights and ModelPS uses them for the weighted colour sum.
use bevy::asset::embedded_asset;
use bevy::mesh::{MeshVertexAttribute, MeshVertexBufferLayoutRef};
use bevy::pbr::{
    ExtendedMaterial, MaterialExtension, MaterialExtensionKey, MaterialExtensionPipeline,
};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, RenderPipelineDescriptor, ShaderType, SpecializedMeshPipelineError, VertexFormat,
};
use bevy::shader::ShaderRef;

pub type M3LayerMaterial = ExtendedMaterial<StandardMaterial, M3LayerExtension>;
pub(crate) const M3_LAYER_WEIGHTS: MeshVertexAttribute =
    MeshVertexAttribute::new("M3_LayerWeights", 0x4d33_0001, VertexFormat::Float32x4);

pub struct M3LayerPlugin;
impl Plugin for M3LayerPlugin {
    fn build(&self, app: &mut App) {
        bevy::shader::load_shader_library!(app, "clutter_deform.wesl");
        embedded_asset!(app, "m3_layers.wesl");
        app.add_plugins(MaterialPlugin::<M3LayerMaterial>::default())
            .add_systems(Update, sync_m3_ramps);
    }
}

#[derive(ShaderType, Reflect, Debug, Clone)]
pub struct M3LayerParams {
    /// RGB multiplier and opacity.
    pub colour: [Vec4; 3],
    pub colour_slots: Vec4,
    pub fallback_weights: Vec4,
    pub normal_slots: UVec4,
    pub alternate_uv: UVec4,
    pub wind: [Vec4; 2],
    /// x: MaterialData rim/backlight strength (0 = off), y: MaterialData row (assumed default 0).
    pub rim: Vec4,
    /// Placement colour multiplier for the overlay layers (the base colour is tinted on the material).
    pub tint: Vec4,
}

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
pub struct M3LayerExtension {
    #[uniform(100)]
    pub params: M3LayerParams,
    #[texture(101)]
    #[sampler(107)]
    pub layer1: Option<Handle<Image>>,
    #[texture(102)]
    pub layer2: Option<Handle<Image>>,
    #[texture(103)]
    pub layer3: Option<Handle<Image>>,
    #[texture(104)]
    pub normal1: Option<Handle<Image>>,
    #[texture(105)]
    pub normal2: Option<Handle<Image>>,
    #[texture(106)]
    pub normal3: Option<Handle<Image>>,
    /// Art\Dev\MaterialData ramps (shared with the terrain), bound once loaded.
    #[texture(108, filterable = false)]
    pub ramps: Option<Handle<Image>>,
    /// Sky irradiance cubemap used as the reflection source of ramp row 3.
    #[texture(109, dimension = "cube")]
    pub env: Option<Handle<Image>>,
}

impl MaterialExtension for M3LayerExtension {
    fn vertex_shader() -> ShaderRef {
        Self::fragment_shader()
    }

    fn fragment_shader() -> ShaderRef {
        "embedded://ParaWorldEditor/m3_layers.wesl".into()
    }

    fn prepass_vertex_shader() -> ShaderRef {
        Self::vertex_shader()
    }

    fn prepass_fragment_shader() -> ShaderRef {
        Self::fragment_shader()
    }

    fn specialize(
        _pipeline: &MaterialExtensionPipeline,
        descriptor: &mut RenderPipelineDescriptor,
        layout: &MeshVertexBufferLayoutRef,
        _key: MaterialExtensionKey<Self>,
    ) -> Result<(), SpecializedMeshPipelineError> {
        let weights = layout
            .0
            .get_layout(&[M3_LAYER_WEIGHTS.at_shader_location(10)])?;
        descriptor.vertex.buffers[0]
            .attributes
            .push(weights.attributes[0]);
        Ok(())
    }
}

pub(crate) struct LayerTextures {
    pub colour: Option<Handle<Image>>,
    pub normal: Option<Handle<Image>>,
    pub opacity: f32,
    pub tint: [f32; 3],
    pub secondary_uv: bool,
}

pub fn extension_for(
    base_colour: Option<&Handle<Image>>,
    overlays: &[LayerTextures],
    cutout: bool,
) -> Option<M3LayerExtension> {
    let sampler_source = overlays
        .iter()
        .take(3)
        .find_map(|layer| layer.colour.as_ref().or(layer.normal.as_ref()));
    // Plain textured parts also take this path so that the MaterialData rim ramp applies to them.
    if sampler_source.is_none() && base_colour.is_none() && !cutout {
        return None;
    }
    let mut colour_slots = Vec4::ZERO;
    let mut normal_slots = UVec4::ZERO;
    let mut alternate_uv = UVec4::ZERO;
    let mut colour = [Vec4::ONE; 3];
    let mut colours = [None, None, None];
    let mut normals = [None, None, None];
    colour_slots.x = f32::from(
        base_colour.is_some() || !overlays.iter().take(3).any(|layer| layer.colour.is_some()),
    );
    for (slot, layer) in overlays.iter().take(3).enumerate() {
        colour_slots[slot + 1] = f32::from(layer.colour.is_some());
        normal_slots[slot] = u32::from(layer.normal.is_some());
        alternate_uv[slot] = u32::from(layer.secondary_uv);
        colours[slot] = layer.colour.clone();
        normals[slot] = layer.normal.clone();
        colour[slot] = Vec3::from_array(layer.tint)
            .clamp(Vec3::ZERO, Vec3::splat(64.0))
            .extend(layer.opacity.clamp(0.0, 1.0));
    }
    let first = colour_slots
        .to_array()
        .iter()
        .position(|&slot| slot > 0.0)
        .unwrap_or(0);
    let mut fallback_weights = Vec4::ZERO;
    fallback_weights[first] = 1.0;
    let [layer1, layer2, layer3] = colours;
    let [normal1, normal2, normal3] = normals;
    Some(M3LayerExtension {
        params: M3LayerParams {
            colour,
            colour_slots,
            fallback_weights,
            normal_slots,
            alternate_uv,
            wind: [Vec4::ZERO; 2],
            rim: Vec4::ZERO,
            tint: Vec4::ONE,
        },
        // The shader uses one repeat sampler for color and normal maps.
        layer1: layer1.or_else(|| sampler_source.or(base_colour).cloned()),
        layer2,
        layer3,
        normal1,
        normal2,
        normal3,
        ramps: None,
        env: None,
    })
}

/// Binds the MaterialData ramp texture to every layered M3 material once it has been loaded.
pub fn sync_m3_ramps(
    ramps: Res<crate::terrain_splat::MaterialRamps>,
    env: Res<crate::sky::SkyEnvironment>,
    mut materials: ResMut<Assets<M3LayerMaterial>>,
) {
    let Some(handle) = ramps.handle() else { return };
    if crate::shot::ramps_disabled() { return; }
    // z: reflection cubemap bound, w: its intensity (cd/m2).
    let env_flag = f32::from(env.image.is_some());
    let stale: Vec<_> = materials.iter()
        .filter(|(_, m)| {
            m.extension.ramps.as_ref() != Some(&handle)
                || m.extension.env != env.image
                || (m.extension.params.rim.w - env.intensity).abs() > 1e-3
        })
        .map(|(id, _)| id).collect();
    for id in stale {
        if let Some(mut m) = materials.get_mut(id) {
            m.extension.ramps = Some(handle.clone());
            m.extension.env = env.image.clone();
            m.extension.params.rim = Vec4::new(1.0, 0.0, env_flag, env.intensity);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absent_layers_do_not_allocate_shader_material() {
        assert!(extension_for(None, &[], false).is_none());
        assert_eq!(
            extension_for(None, &[], true).unwrap().params.colour_slots,
            Vec4::X
        );
    }

    #[test]
    fn layer_slots_remain_stable_with_missing_middle_texture() {
        let ext = extension_for(
            None,
            &[
                LayerTextures {
                    colour: None,
                    normal: None,
                    opacity: 1.0,
                    tint: [1.0; 3],
                    secondary_uv: true,
                },
                LayerTextures {
                    colour: Some(Handle::default()),
                    normal: Some(Handle::default()),
                    opacity: 0.3,
                    tint: [2.0, 1.0, 1.0],
                    secondary_uv: false,
                },
            ],
            false,
        )
        .unwrap();
        assert_eq!(ext.params.colour_slots, Vec4::Z);
        assert_eq!(ext.params.fallback_weights, Vec4::Z);
        assert_eq!(ext.params.normal_slots, UVec4::Y);
        assert_eq!(ext.params.alternate_uv, UVec4::X);
        assert_eq!(ext.params.colour[1], Vec4::new(2.0, 1.0, 1.0, 0.3));
    }
}
