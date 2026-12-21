//! Per-placement colour multiplier of AREA props (record +80, u32 ARGB, neutral 0x7F..0x80).
//! Meshes of tinted props are switched to tinted material variants, shared per (material, tint).
use std::collections::HashMap;
use bevy::prelude::*;
use crate::m3_layers::M3LayerMaterial;

#[derive(Component, Clone, Copy)]
pub struct PropTint(pub u32);

/// Linear-space multiplier; `None` for neutral records. The game multiplies in gamma space.
pub fn factor(argb: u32) -> Option<Vec3> {
    let channel = |shift: u32| {
        let v = ((argb >> shift) & 0xFF) as f32;
        if (126.0..=129.0).contains(&v) { 1.0 } else { (v / 127.5).powf(2.2) }
    };
    let rgb = Vec3::new(channel(16), channel(8), channel(0));
    // Records without a colour (0) stay untouched.
    (argb & 0x00FF_FFFF != 0 && rgb != Vec3::ONE).then_some(rgb)
}

fn tinted(colour: Color, tint: Vec3) -> Color {
    let c = colour.to_linear();
    Color::linear_rgba(c.red * tint.x, c.green * tint.y, c.blue * tint.z, c.alpha)
}

pub fn apply_prop_tints(
    mut commands: Commands,
    roots: Query<&PropTint>,
    plain: Query<(Entity, &ChildOf, &MeshMaterial3d<StandardMaterial>), Added<MeshMaterial3d<StandardMaterial>>>,
    layered: Query<(Entity, &ChildOf, &MeshMaterial3d<M3LayerMaterial>), Added<MeshMaterial3d<M3LayerMaterial>>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut layer_materials: ResMut<Assets<M3LayerMaterial>>,
    mut plain_cache: Local<HashMap<(AssetId<StandardMaterial>, u32), Handle<StandardMaterial>>>,
    mut layer_cache: Local<HashMap<(AssetId<M3LayerMaterial>, u32), Handle<M3LayerMaterial>>>,
) {
    for (entity, parent, material) in &plain {
        let Ok(&PropTint(argb)) = roots.get(parent.parent()) else { continue };
        let Some(tint) = factor(argb) else { continue };
        let key = (material.0.id(), argb);
        let handle = match plain_cache.get(&key) {
            Some(handle) => handle.clone(),
            None => {
                let Some(mut variant) = materials.get(key.0).cloned() else { continue };
                variant.base_color = tinted(variant.base_color, tint);
                let handle = materials.add(variant);
                plain_cache.insert(key, handle.clone());
                handle
            }
        };
        commands.entity(entity).insert(MeshMaterial3d(handle));
    }
    for (entity, parent, material) in &layered {
        let Ok(&PropTint(argb)) = roots.get(parent.parent()) else { continue };
        let Some(tint) = factor(argb) else { continue };
        let key = (material.0.id(), argb);
        let handle = match layer_cache.get(&key) {
            Some(handle) => handle.clone(),
            None => {
                let Some(mut variant) = layer_materials.get(key.0).cloned() else { continue };
                variant.base.base_color = tinted(variant.base.base_color, tint);
                variant.extension.params.tint = tint.extend(1.0);
                let handle = layer_materials.add(variant);
                layer_cache.insert(key, handle.clone());
                handle
            }
        };
        commands.entity(entity).insert(MeshMaterial3d(handle));
    }
}

#[cfg(test)]
mod tests {
    use super::factor;

    #[test]
    fn neutral_and_empty_records_are_untouched() {
        assert_eq!(factor(0xFF80_7F7F), None);
        assert_eq!(factor(0), None);
    }

    #[test]
    fn channels_are_argb() {
        let tint = factor(0xFF68_3D00).unwrap();
        assert!(tint.x > tint.y && tint.y > tint.z && tint.z == 0.0);
    }
}
