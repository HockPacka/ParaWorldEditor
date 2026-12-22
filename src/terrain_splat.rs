//! Runtime 4-layer terrain splatting, like the original LandPS shader: the WorldLayer
//! textures stay at full resolution in a texture array and are tiled and blended per
//! pixel with the decoded weight map and macro tint, instead of being baked into an atlas.
//!
//! Bindings (extension slots start at 100, see `terrain_splat.wesl`):
//!   100 params | 101 albedo array + 102 sampler | 103 normal array
//!   104 source weight map + 105 sampler | 106 macro tint | 107 cell layers | 108 paint weights
use bevy::asset::embedded_asset;
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::asset::RenderAssetUsages;
use bevy::render::render_resource::{AsBindGroup, ShaderType, Extent3d, TextureDimension, TextureFormat, TextureViewDescriptor, TextureViewDimension};
use bevy::shader::ShaderRef;
use crate::terrain_material::{LayerArrays, LoadedLayer};
use wildstar_formats::tbl::{TerrainHeightBlend, TerrainProjection};

pub type TerrainMaterial = ExtendedMaterial<StandardMaterial, SplatExt>;

/// Array index meaning "no layer in this slot".
pub const NO_LAYER: u8 = 255;
/// Maximum number of texture array layers in a tile.
pub const MAX_LAYERS: usize = 254;
pub const CELLS_PER_SIDE: usize = 16;
pub const CELL_TEXEL_INTERVALS: usize = 64;
pub const SPLAT_CELL_SAMPLES: usize = CELL_TEXEL_INTERVALS + 1;
pub const SPLAT_MAP_SIDE: usize = CELLS_PER_SIDE * SPLAT_CELL_SAMPLES;

pub fn write_weight_sample(dst: &mut [u8], sample: [f32; 4]) {
    for (out, channel) in dst.chunks_exact_mut(2).zip(sample) {
        out.copy_from_slice(&half::f16::from_f32(channel).to_le_bytes());
    }
}

#[derive(Clone, Copy)]
pub struct SplatLayer {
    pub repeats_per_meter: f32,
    pub projection: TerrainProjection,
    pub height_blend: Option<TerrainHeightBlend>,
    /// WorldLayer.materialType (MaterialData ramp row).
    pub material: u32,
    pub world_layer: u32,
}

/// Decodes `Art\\Dev\\MaterialData.tex` (TEX storage format 18 = RGBA16F, 112-byte header) for the GPU.
fn load_material_ramps(index: &wildstar_formats::assets::AssetIndex) -> Option<Image> {
    let asset = index.resolve("Art\\Dev\\MaterialData.tex")?;
    let bytes = std::fs::read(&asset.path).ok()?;
    if bytes.len() < 36 || &bytes[0..3] != b"XFG" {
        return None;
    }
    let word = |o: usize| u32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
    let (w, h, format) = (word(8), word(12), word(28));
    let size = (w as usize) * (h as usize) * 8;
    if format != 18 || w == 0 || h == 0 || bytes.len() < 112 + size {
        return None;
    }
    let mut image = Image::new(
        Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        TextureDimension::D2,
        bytes[112..112 + size].to_vec(),
        TextureFormat::Rgba16Float,
        RenderAssetUsages::default(),
    );
    image.sampler = bevy::image::ImageSampler::nearest();
    Some(image)
}

#[derive(Resource, Default)]
pub struct MaterialRamps {
    handle: Option<Handle<Image>>,
    tried: bool,
}

impl MaterialRamps {
    pub fn handle(&self) -> Option<Handle<Image>> {
        self.handle.clone()
    }
}

/// Loads the material ramp texture once the ClientData index exists and binds it to every terrain material.
pub fn sync_material_ramps(
    client: Res<crate::client_data::ClientFiles>,
    mut ramps: ResMut<MaterialRamps>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<TerrainMaterial>>,
) {
    if !ramps.tried {
        let Some(index) = client.index.as_deref() else { return };
        ramps.tried = true;
        ramps.handle = load_material_ramps(index).map(|image| images.add(image));
    }
    let Some(handle) = ramps.handle.clone() else { return };
    if crate::shot::ramps_disabled() { return; }
    let stale: Vec<_> = materials.iter()
        .filter(|(_, m)| m.extension.ramps.as_ref() != Some(&handle))
        .map(|(id, _)| id).collect();
    for id in stale {
        if let Some(mut m) = materials.get_mut(id) {
            m.extension.ramps = Some(handle.clone());
            m.extension.params.lighting.y = 1.0;
        }
    }
}

/// The client was seen not to upload WorldLayer.materialType as a MaterialData row, while a failed
/// lookup defaults to row 0; treat materialType as a row only if that is ever confirmed.
const TERRAIN_MATERIAL_TYPE_IS_ROW: bool = false;

pub struct TerrainSplatPlugin;
impl Plugin for TerrainSplatPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "terrain_splat.wesl");
        app.add_plugins(MaterialPlugin::<TerrainMaterial>::default())
            .init_resource::<MaterialRamps>()
            .add_systems(Update, (sync_material_ramps, sync_layer_scale));
    }
}

#[derive(ShaderType, Reflect, Debug, Clone)]
pub struct SplatParams {
    /// 0 = plain StandardMaterial (debug views), 1 = splat colour.
    pub enabled: u32,
    pub has_normals: u32,
    /// 0 = macro tint off, 1 = full strength (blend towards neutral in between).
    pub tint_strength: f32,
    /// 0 = multiply in linear light, 1 = multiply in sRGB/gamma space (how the old atlas bake worked).
    pub tint_gamma: u32,
    /// X: repeats per metre. Y: projection. ZW: height scale and offset.
    /// Negative Z means that the layer's height data is unavailable.
    pub layers: [Vec4; MAX_LAYERS],
    /// x: debug (0=lit, 1=albedo, 2=RGBA weights, 3=selected weight,
    /// 4=macro color, 5=BC2 alpha, 6=normals, 7=clay).
    /// y: weight layer slot, z: use tangent-space normal maps.
    pub debug_options: UVec4,
    /// x: user-facing texture tiling multiplier, y: normal intensity,
    /// zw: turn and height of the clay light in radians.
    pub surface_options: Vec4,
    /// Sky LightingSH irradiance coefficients (rgb per basis function).
    pub sh: [Vec4; 9],
    /// x: directional SH ambient strength (0 = flat Bevy ambient).
    pub lighting: Vec4,
}
impl Default for SplatParams {
    fn default() -> Self {
        Self { enabled: 0, has_normals: 0, tint_strength: 1.0, tint_gamma: 1,
            layers: [Vec4::ZERO; MAX_LAYERS], debug_options: UVec4::new(0,0,1,0),
            surface_options: Vec4::new(1.0,1.0,0.0,0.0),
            sh: [Vec4::ZERO; 9], lighting: Vec4::ZERO }
    }
}

#[derive(Asset, AsBindGroup, Reflect, Debug, Clone, Default)]
pub struct SplatExt {
    #[uniform(100)]
    pub params: SplatParams,
    #[texture(101, dimension = "2d_array")]
    #[sampler(102)]
    pub albedo: Option<Handle<Image>>,
    #[texture(103, dimension = "2d_array")]
    pub normals: Option<Handle<Image>>,
    #[texture(104)]
    #[sampler(105)]
    pub weights: Option<Handle<Image>>,
    #[texture(106)]
    pub tint: Option<Handle<Image>>,
    #[texture(107, filterable = false)]
    pub cell_layers: Option<Handle<Image>>,
    #[texture(108)]
    pub paint_weights: Option<Handle<Image>>,
    /// Art\Dev\MaterialData (RGBA16F 256x276): 4 lighting ramps per material, column = N.L*0.5+0.5.
    #[texture(109, filterable = false)]
    pub ramps: Option<Handle<Image>>,
    /// `(WorldLayer ID, repeats per metre from the table)` of each texture array layer.
    pub layer_bases: Vec<(u32, f32)>,
    /// Texels of the arrays, to add a layer without loading the others again.
    #[reflect(ignore)]
    pub layer_data: LayerData,
}

/// The layers in a tile's texture arrays, and the arrays' edge length.
#[derive(Clone, Default)]
pub struct LayerData {
    pub layers: Vec<LoadedLayer>,
    pub side: usize,
}
impl std::fmt::Debug for LayerData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} layers of {} px", self.layers.len(), self.side)
    }
}

impl SplatExt {
    /// Applies the brush's per-texture size factors; true when a value changed.
    pub fn needs_layer_scale(&self, scales: &std::collections::BTreeMap<u32, f32>) -> bool {
        self.layer_bases.iter().zip(&self.params.layers).any(|(&(id, base), layer)| {
            layer.x != base / scales.get(&id).copied().unwrap_or(1.0)
        })
    }
    pub fn apply_layer_scale(&mut self, scales: &std::collections::BTreeMap<u32, f32>) {
        for (&(id, base), layer) in self.layer_bases.iter().zip(self.params.layers.iter_mut()) {
            layer.x = base / scales.get(&id).copied().unwrap_or(1.0);
        }
    }
}

/// Keeps every terrain material, including newly streamed tiles, at the chosen texture sizes.
pub fn sync_layer_scale(
    paint: Res<crate::terrain_paint::TerrainPaint>,
    mut materials: ResMut<Assets<TerrainMaterial>>,
) {
    let stale: Vec<_> = materials.iter()
        .filter(|(_, m)| m.extension.needs_layer_scale(&paint.layer_scale))
        .map(|(id, _)| id).collect();
    for id in stale {
        if let Some(mut m) = materials.get_mut(id) {
            m.extension.apply_layer_scale(&paint.layer_scale);
        }
    }
}

impl MaterialExtension for SplatExt {
    fn fragment_shader() -> ShaderRef {
        "embedded://ParaWorldEditor/terrain_splat.wesl".into()
    }
}

/// CPU side result of baking one tile; turned into assets on the main thread.
pub struct SplatData {
    pub albedo: Image,
    pub normals: Image,
    pub weights: Image,
    pub authoring_weights: Vec<u8>,
    pub tint: Image,
    pub cell_layers: Image,
    pub layers: Vec<LoadedLayer>,
    pub layer_side: usize,
    pub has_normals: bool,
    pub layer_count: usize,
}

fn paint_weight_image(pixels: Option<Vec<u8>>) -> Image {
    let (side, data) = pixels.map_or_else(|| (1, vec![0; 4]), |data| (SPLAT_MAP_SIDE as u32, data));
    Image::new(
        Extent3d { width: side, height: side, depth_or_array_layers: 1 },
        TextureDimension::D2, data, TextureFormat::Rgba8Unorm, RenderAssetUsages::default(),
    )
}

impl SplatExt {
    /// Put other texture arrays in place. `cell_layers` has to follow.
    pub fn set_layers(&mut self, images: &mut Assets<Image>, arrays: LayerArrays, side: usize) {
        self.params.has_normals = arrays.has_normals as u32;
        self.layer_bases = arrays.layers.iter().map(|l| (l.info.world_layer, l.info.repeats_per_meter)).collect();
        for (out, layer) in self.params.layers.iter_mut().zip(arrays.layers.iter().map(|l| &l.info)) {
            let (scale, offset) = layer.height_blend.map_or((-1.0, 0.0), |height| (height.scale, height.offset));
            // y packs projection (bits 0-1) and the MaterialData row (x4).
            *out = Vec4::new(layer.repeats_per_meter, (layer.projection as u32 + 4 * if TERRAIN_MATERIAL_TYPE_IS_ROW { layer.material.min(68) } else { 0 }) as f32, scale, offset);
        }
        self.albedo = Some(images.add(arrays.albedo));
        self.normals = Some(images.add(arrays.normals));
        self.layer_data = LayerData { layers: arrays.layers, side };
    }
    pub fn set_paint_weights(&mut self, images: &mut Assets<Image>, pixels: Option<Vec<u8>>) {
        let next = paint_weight_image(pixels);
        if let Some(mut image) = self.paint_weights.as_ref().and_then(|handle| images.get_mut(handle)) {
            if image.size() == next.size() {
                image.data = next.data;
                return;
            }
        }
        self.paint_weights = Some(images.add(next));
    }
}

/// Create a fallback SplatExt with valid dummy 2D array and 2D textures so WGPU bindgroup validation never fails on un-splatted tiles.
pub fn fallback_extension(images: &mut Assets<Image>) -> SplatExt {
    let dummy_array = {
        let mut img = Image::new_uninit(
            Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            TextureDimension::D2,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::default(),
        );
        img.data = Some(vec![255, 255, 255, 255]);
        img.texture_view_descriptor = Some(TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2Array),
            ..default()
        });
        images.add(img)
    };
    let dummy_normals = {
        let mut img = Image::new_uninit(
            Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            TextureDimension::D2,
            TextureFormat::Rgba8Unorm,
            RenderAssetUsages::default(),
        );
        img.data = Some(vec![128, 128, 255, 255]);
        img.texture_view_descriptor = Some(TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2Array),
            ..default()
        });
        images.add(img)
    };
    let dummy_2d = {
        let mut img = Image::new_uninit(
            Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            TextureDimension::D2,
            TextureFormat::Rgba8Unorm,
            RenderAssetUsages::default(),
        );
        img.data = Some(vec![0, 0, 0, 0]);
        images.add(img)
    };
    SplatExt {
        params: SplatParams { enabled: 0, has_normals: 0, ..default() },
        albedo: Some(dummy_array),
        normals: Some(dummy_normals),
        weights: Some(dummy_2d.clone()),
        tint: Some(dummy_2d.clone()),
        cell_layers: Some(dummy_2d.clone()),
        paint_weights: Some(dummy_2d),
        ramps: None,
        layer_bases: Vec::new(),
        layer_data: LayerData::default(),
    }
}

impl SplatData {
    pub fn into_extension(self, images: &mut Assets<Image>, enabled: bool) -> SplatExt {
        let mut ext = SplatExt {
            params: SplatParams { enabled: enabled as u32, ..default() },
            weights: Some(images.add(self.weights)),
            tint: Some(images.add(self.tint)),
            cell_layers: Some(images.add(self.cell_layers)),
            paint_weights: Some(images.add(paint_weight_image(None))),
            ..default()
        };
        ext.set_layers(images, LayerArrays { albedo: self.albedo, normals: self.normals,
            layers: self.layers, has_normals: self.has_normals }, self.layer_side);
        ext
    }
}

/// Live tint settings, applied to every terrain material.
#[derive(Clone, Copy, PartialEq)]
pub struct TintSettings {
    pub strength: f32,
    pub gamma_space: bool,
    /// 0 Auto: Bit 3 with Bit 13 fallback. 1 Bit 3 only, 2 Bit 13 only.
    /// Only standalone AREA currently supports on-the-fly switching.
    pub color_source: u32,
    /// 0 Lit, 1 Albedo, 2 All weights, 3 one layer, 4 RGB, 5 BC2 alpha, 6 normal.
    pub debug_mode: u32,
    pub debug_slot: u32,
    pub show_normals: bool,
    pub normal_strength: f32,
    pub tiling_scale: f32,
    /// Light of the clay view in degrees: turn, height above the horizon.
    pub clay_light: [f32; 2],
}

/// `debug_mode` of the clay view.
pub const CLAY: u32 = 7;
impl Default for TintSettings {
    fn default() -> Self {
        Self { strength: 1.0, gamma_space: true, color_source: 0,
            debug_mode: 0, debug_slot: 0, show_normals: true,
            normal_strength: 1.0, tiling_scale: 1.0, clay_light: [225.0, 30.0] }
    }
}

impl TintSettings {
    pub fn configure_params(&self,params:&mut SplatParams) {
        params.tint_strength=self.strength;
        params.tint_gamma=self.gamma_space as u32;
        params.debug_options=UVec4::new(self.debug_mode.min(CLAY),
            self.debug_slot.min(3),self.show_normals as u32,0);
        params.surface_options=Vec4::new(
            self.tiling_scale.clamp(0.25,8.0),
            self.normal_strength.clamp(0.0,2.0),
            self.clay_light[0].to_radians(),self.clay_light[1].to_radians(),
        );
    }
    pub fn apply(&self, materials: &mut Assets<TerrainMaterial>) {
        for (_, material) in materials.iter_mut() {
            self.configure_params(&mut material.extension.params);
        }
    }
}
