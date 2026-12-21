use bevy::asset::embedded_asset;
use bevy::camera::visibility::NoFrustumCulling;
use bevy::mesh::{Indices, MeshVertexBufferLayoutRef};
use bevy::pbr::{MaterialPipeline, MaterialPipelineKey};
use bevy::prelude::*;
use bevy::render::render_resource::{
    AsBindGroup, CompareFunction, PrimitiveTopology, RenderPipelineDescriptor, ShaderType,
    SpecializedMeshPipelineError,
};
use bevy::shader::ShaderRef;

use crate::sky::SkyManager;

const LONGITUDES: u32 = 32;
pub(super) const BAND_COUNT: usize = 16;
// The client reads the pole height and successive band decrements.
const BAND_STEPS: [f32; BAND_COUNT] = [
    10.0, 2.4042461, 3.863703, 1.317837, 0.682163, 0.428825, 0.303225, 0.232673,
    0.189977, 0.163137, 0.146264, 0.136297, 0.131653, 0.5773500, 1.154701, 3.267949,
];

pub(super) fn sky_band_heights() -> [f32; BAND_COUNT] {
    let mut height = BAND_STEPS[0];
    std::array::from_fn(|band| {
        if band != 0 {
            height -= BAND_STEPS[band];
        }
        height
    })
}

#[derive(Clone, Debug, Default, PartialEq, ShaderType)]
pub(super) struct SkyGradient {
    pub coefficients: [Vec4; 9],
    pub bands: [Vec4; BAND_COUNT],
}

impl SkyGradient {
    pub fn add_weighted(&mut self, other: &Self, weight: f32) {
        for (sum, coeff) in self.coefficients.iter_mut().zip(other.coefficients) {
            *sum += coeff * weight;
        }
        for (sum, band) in self.bands.iter_mut().zip(other.bands) {
            *sum += band * weight;
        }
    }

    fn flat(color: Color) -> Self {
        let linear = color.to_linear();
        Self {
            bands: [Vec4::new(linear.red, linear.green, linear.blue, 0.0); BAND_COUNT],
            ..default()
        }
    }
}

pub(super) struct SkyDomePlugin;

impl Plugin for SkyDomePlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "sky_dome.wesl");
        app.add_plugins(MaterialPlugin::<SkyDomeMaterial>::default())
            .add_systems(Startup, spawn_sky_dome);
    }
}

#[derive(Asset, AsBindGroup, Clone, Debug, TypePath)]
pub(super) struct SkyDomeMaterial {
    #[uniform(0)]
    gradient: SkyGradient,
}

impl Material for SkyDomeMaterial {
    fn vertex_shader() -> ShaderRef {
        "embedded://ParaWorldEditor/sky_dome.wesl".into()
    }

    fn fragment_shader() -> ShaderRef {
        Self::vertex_shader()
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

fn sky_dome_mesh() -> Mesh {
    let mut positions = vec![[0.0, BAND_STEPS[0], 0.0]];
    let mut bands = vec![[0.0, 0.0]];
    for (band, height) in sky_band_heights().into_iter().enumerate().skip(1) {
        if band == BAND_COUNT - 1 {
            positions.push([0.0, height, 0.0]);
            bands.push([band as f32, 0.0]);
            break;
        }
        for longitude in 0..LONGITUDES {
            let angle = std::f32::consts::TAU * longitude as f32 / LONGITUDES as f32;
            let (sin, cos) = angle.sin_cos();
            positions.push([cos, height, sin]);
            bands.push([band as f32, 0.0]);
        }
    }

    let bottom = positions.len() as u32 - 1;
    let last_ring = bottom - LONGITUDES;
    let mut indices = Vec::new();
    for longitude in 0..LONGITUDES {
        let next = (longitude + 1) % LONGITUDES;
        indices.extend([0, next + 1, longitude + 1]);
        for ring in 0..(BAND_COUNT as u32 - 3) {
            let upper = 1 + ring * LONGITUDES;
            let lower = upper + LONGITUDES;
            indices.extend([
                upper + longitude, upper + next, lower + longitude,
                lower + longitude, upper + next, lower + next,
            ]);
        }
        indices.extend([last_ring + longitude, last_ring + next, bottom]);
    }

    Mesh::new(PrimitiveTopology::TriangleList, default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, bands)
        .with_inserted_indices(Indices::U32(indices))
}

/// The gradient dome, hidden by the "Sky" switch.
#[derive(Component)]
pub struct SkyDome;

fn spawn_sky_dome(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<SkyDomeMaterial>>,
) {
    commands.spawn((
        Mesh3d(meshes.add(sky_dome_mesh())),
        MeshMaterial3d(materials.add(SkyDomeMaterial { gradient: default() })),
        NoFrustumCulling,
        SkyDome,
        Visibility::Hidden,
    ));
}

pub(super) fn update_sky_dome(
    sky: Res<SkyManager>,
    client: Res<crate::client_data::ClientFiles>,
    mut materials: ResMut<Assets<SkyDomeMaterial>>,
    mut domes: Query<(&MeshMaterial3d<SkyDomeMaterial>, &mut Visibility)>,
) {
    for (material, mut visibility) in &mut domes {
        let evaluated = sky.current_evaluated.as_ref().filter(|_| client.index.is_some());
        let Some(evaluated) = evaluated else {
            visibility.set_if_neq(Visibility::Hidden);
            continue;
        };
        let gradient = evaluated.sky_gradient.clone()
            .unwrap_or_else(|| SkyGradient::flat(evaluated.horizon_fog_mod));
        if let Some(mut current) = materials.get_mut(&material.0)
            && current.gradient != gradient
        {
            current.gradient = gradient;
        }
        visibility.set_if_neq(Visibility::Visible);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::mesh::VertexAttributeValues;

    #[test]
    fn dome_uses_native_poles_horizon_and_ring_topology() {
        let mesh = sky_dome_mesh();
        let Some(VertexAttributeValues::Float32x3(positions)) =
            mesh.attribute(Mesh::ATTRIBUTE_POSITION) else { panic!("sky positions") };
        let Some(VertexAttributeValues::Float32x2(bands)) =
            mesh.attribute(Mesh::ATTRIBUTE_UV_0) else { panic!("sky bands") };
        assert_eq!(positions.len(), 450);
        assert_eq!(positions[0], [0.0, 10.0, 0.0]);
        assert!((positions[449][1] + 5.0).abs() < 1e-5);
        let horizon = 1 + (12 - 1) * LONGITUDES as usize;
        assert!(positions[horizon][1].abs() < 1e-5);
        assert_eq!(bands[horizon], [12.0, 0.0]);
        let indices = mesh.indices().unwrap();
        assert_eq!(indices.len(), 2688);
        assert!(indices.iter().all(|index| index < positions.len()));
    }
}
