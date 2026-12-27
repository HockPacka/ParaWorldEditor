//! The piece in hand as it will look: its ground with textures and colour, its
//! water and its objects, drawn where it would go. Nothing of the map changes.
use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::NoFrustumCulling;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use wildstar_formats::assets::AssetIndex;
use wildstar_formats::tbl::WorldLayer;

use crate::area_ops::Key;
use crate::area_tool::Copied;
use crate::minimap::Tiled;
use crate::prop_edit::{Pose, PropScene};

/// Longest side of the picture of a piece.
const MOST: i32 = 1024;
/// Objects shown with a piece; more would make following the pointer slow.
pub const OBJECTS: usize = 400;

/// A piece seen from above: the colour of its ground without light.
pub struct Look {
    pub width: usize,
    pub height: usize,
    /// Offset in the piece of the first pixel, and metres per pixel.
    pub low: Vec2,
    pub step: f32,
    pub rgba: Vec<u8>,
}

impl Look {
    pub fn new(copied: &Copied, library: &[WorldLayer], index: Option<&AssetIndex>) -> Option<Self> {
        let (low, high) = crate::area_ops::bounds(copied.textures.keys())?;
        let every = ((high.0 - low.0).max(high.1 - low.1) / MOST + 1).max(1);
        let mut tiles: HashMap<u32, Option<Tiled>> = HashMap::new();
        for id in copied.textures.values().flatten().filter(|l| l.1 > 0.0).map(|l| l.0) {
            tiles.entry(id).or_insert_with(|| {
                let layer = library.iter().find(|l| l.id == id)?;
                let image = if crate::own_materials::is_own(&layer.color_map) {
                    crate::own_materials::load_colour(&layer.color_map, 64).ok()?
                } else {
                    let asset = index?.resolve(&layer.color_map)?;
                    wildstar_formats::tex::decode_tex(&std::fs::read(&asset.path).ok()?, 64).ok()?
                };
                Some(Tiled::new(image.width as usize, image.height as usize, &image.rgba, layer.meters_per_tile.max(0.5)))
            });
        }
        let (width, height) = (((high.0 - low.0) / every + 1) as usize, ((high.1 - low.1) / every + 1) as usize);
        let mut rgba = Vec::with_capacity(width * height * 4);
        for z in 0..height as i32 {
            for x in 0..width as i32 {
                let texel = (low.0 + x * every, low.1 + z * every);
                let Some(layers) = copied.textures.get(&texel) else { rgba.extend([0; 4]); continue };
                let at = copied.clip.centre + (Vec2::new(texel.0 as f32, texel.1 as f32) + 0.5) * 0.5;
                let (mut colour, mut total) = (Vec3::ZERO, 0.0);
                for (id, share) in layers.iter().filter(|l| l.1 > 0.0) {
                    let Some(Some(tile)) = tiles.get(id) else { continue };
                    colour += Vec3::from_array(tile.at(at.x, at.y)) * *share;
                    total += share;
                }
                let colour = if total > 0.001 { colour / total } else { Vec3::splat(116.0) };
                // The neutral ground colour is 128.
                let tint = copied.colors.get(&texel).map_or(Vec3::ONE, |c| Vec3::new(c[0] as f32, c[1] as f32, c[2] as f32) / 128.0);
                rgba.extend((colour * tint).to_array().map(|v| v.clamp(0.0, 255.0) as u8));
                rgba.push(255);
            }
        }
        Some(Self { width, height, low: Vec2::new(low.0 as f32, low.1 as f32) * 0.5, step: every as f32 * 0.5, rgba })
    }

    /// Where an offset in the piece lies in the picture, 0 to 1.
    fn uv(&self, offset: Vec2) -> Vec2 {
        (offset - self.low) / self.step / Vec2::new(self.width as f32, self.height as f32)
    }

    pub fn colour(&self, offset: Vec2) -> Option<[u8; 3]> {
        let at = ((offset - self.low) / self.step).floor();
        if at.cmplt(Vec2::ZERO).any() || at.x as usize >= self.width || at.y as usize >= self.height { return None; }
        let i = (at.y as usize * self.width + at.x as usize) * 4;
        (self.rgba[i + 3] > 0).then(|| [self.rgba[i], self.rgba[i + 1], self.rgba[i + 2]])
    }
}

/// A piece where it would go.
pub struct Built {
    /// New for each one that was computed.
    pub serial: u64,
    /// Place, height, offset in the piece and share of every point of its ground.
    pub ground: HashMap<Key, (Vec3, Vec2, f32)>,
    pub water: Vec<[Vec3; 3]>,
    pub objects: Vec<(String, Pose)>,
}

/// The ground as triangles: places, picture coordinates, colours, corners.
type Triangles = (Vec<[f32; 3]>, Vec<[f32; 2]>, Vec<[f32; 4]>, Vec<u32>);

fn triangles(ground: &HashMap<Key, (Vec3, Vec2, f32)>, uv: &dyn Fn(Vec2) -> Vec2, light: &dyn Fn(Vec3) -> Vec3) -> Triangles {
    let mut number: HashMap<Key, u32> = HashMap::with_capacity(ground.len());
    let (mut places, mut uvs, mut colours, mut corners) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (&(x, z), &(at, offset, share)) in ground {
        number.insert((x, z), places.len() as u32);
        places.push([at.x, at.y + 0.12, at.z]);
        uvs.push(uv(offset).to_array());
        let height = |k: Key| ground.get(&k).map_or(at.y, |p| p.0.y);
        let normal = Vec3::new(height((x - 1, z)) - height((x + 1, z)), 4.0, height((x, z - 1)) - height((x, z + 1))).normalize();
        let shown = light(normal).max(Vec3::ZERO).powf(2.2);
        colours.push([shown.x, shown.y, shown.z, share.clamp(0.0, 1.0)]);
    }
    for &(x, z) in ground.keys() {
        let at = |dx, dz| number.get(&(x + dx, z + dz)).copied();
        let (Some(a), Some(b), Some(c), Some(d)) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1)) else { continue };
        corners.extend([a, c, b, b, c, d]);
    }
    (places, uvs, colours, corners)
}

#[derive(Default)]
pub struct Drawn {
    serial: Option<u64>,
    /// Ground and water.
    parts: Vec<Entity>,
    picture: Option<(u64, Handle<Image>)>,
}

/// Show the ground and water of the piece in hand.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    mut state: ResMut<crate::ParaWorldState>,
    mut paint: ResMut<crate::terrain_paint::TerrainPaint>,
    client: Res<crate::client_data::ClientFiles>,
    sky: Res<crate::sky::SkyManager>,
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    mut drawn: Local<Drawn>,
) {
    let built = state.area.built.clone();
    if built.is_some() && client.ready() {
        paint.ensure_library(&client);
        state.area.make_look(&paint.library, client.index.as_deref());
    }
    if drawn.serial == built.as_ref().map(|b| b.serial) { return; }
    for entity in drawn.parts.drain(..) { commands.entity(entity).try_despawn(); }
    drawn.serial = built.as_ref().map(|b| b.serial);
    let Some(built) = built else { return };
    let mut spawn = |commands: &mut Commands, (places, uvs, colours, corners): Triangles, material: StandardMaterial| {
        let normals = vec![[0.0, 1.0, 0.0]; places.len()];
        let mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD)
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, places)
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
            .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
            .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colours)
            .with_inserted_indices(Indices::U32(corners));
        commands.spawn((Mesh3d(meshes.add(mesh)), MeshMaterial3d(materials.add(material)), Transform::default(), NoFrustumCulling)).id()
    };
    let flat = StandardMaterial { unlit: true, fog_enabled: false, alpha_mode: AlphaMode::Blend, cull_mode: None, double_sided: true,
        depth_bias: 20.0, ..default() };
    if let Some((number, look)) = state.area.look().filter(|_| state.area.parts.textures) {
        if drawn.picture.as_ref().is_none_or(|p| p.0 != number) {
            let size = Extent3d { width: look.width as u32, height: look.height as u32, depth_or_array_layers: 1 };
            drawn.picture = Some((number, images.add(Image::new(size, TextureDimension::D2, look.rgba.clone(),
                TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::RENDER_WORLD))));
        }
        let picture = drawn.picture.as_ref().map(|p| p.1.clone());
        let ground = triangles(&built.ground, &|offset| look.uv(offset), &|normal| sky.current_evaluated.as_ref()
            .map_or(Vec3::ONE, |s| crate::sky::ground_light(s, state.ambient_light_scale, state.sun_light_scale, normal)));
        if !ground.3.is_empty() {
            drawn.parts.push(spawn(&mut commands, ground, StandardMaterial { base_color_texture: picture, ..flat.clone() }));
        }
    }
    if !built.water.is_empty() {
        let places: Vec<[f32; 3]> = built.water.iter().flatten().map(|p| p.to_array()).collect();
        let count = places.len();
        let water = (places, vec![[0.0; 2]; count], vec![[1.0; 4]; count], (0..count as u32).collect());
        drawn.parts.push(spawn(&mut commands, water, StandardMaterial { base_color: Color::srgba(0.12, 0.45, 0.62, 0.6),
            depth_bias: 40.0, ..flat }));
    }
}

/// Show the objects of the piece in hand.
pub fn objects(state: Res<crate::ParaWorldState>, mut props: PropScene) {
    props.show_pieces(state.area.built.as_ref().map_or(&[], |b| b.objects.as_slice()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ground_is_closed_and_turned_to_the_sky() {
        let ground: HashMap<Key, (Vec3, Vec2, f32)> = (0..3).flat_map(|z| (0..4).map(move |x| ((x, z),
            (Vec3::new(x as f32 * 2.0, 5.0, z as f32 * 2.0), Vec2::new(x as f32, z as f32), 1.0)))).collect();
        let (places, _, _, corners) = triangles(&ground, &|o| o, &|n| n);
        assert_eq!((places.len(), corners.len()), (12, 6 * 6));
        for t in corners.chunks(3) {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| Vec3::from_array(places[i as usize]));
            assert!((b - a).cross(c - a).y > 0.0);
        }
    }

    #[test]
    fn a_look_has_the_ground_colour() {
        let mut copied = Copied::default();
        for x in 0..4 { copied.textures.insert((x, 0), [(9, 1.0), (0, 0.0), (0, 0.0), (0, 0.0)]); }
        copied.colors.insert((1, 0), [64, 128, 255, 9]);
        let look = Look::new(&copied, &[], None).unwrap();
        assert_eq!((look.width, look.height), (4, 1));
        assert_eq!(look.colour(Vec2::new(0.1, 0.1)), Some([116; 3]));
        assert_eq!(look.colour(Vec2::new(0.6, 0.1)), Some([58, 116, 231]));
        assert_eq!(look.colour(Vec2::new(9.0, 0.1)), None);
    }
}
