//! Minimap baker. The client shows `Map/<map>/<map>.<zz><xx>.tex` for a tile: a
//! 512 x 512 top view (1 pixel per metre, x to the right, z downwards), BC1 with
//! all mip levels. This draws terrain layers, colour map, hill shading and water;
//! props are not drawn.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use wildstar_formats::area::texture_write::bc1_encode;
use wildstar_formats::area::{RawArea, WaterBody, tile_heights};
use wildstar_formats::assets::AssetIndex;
use wildstar_formats::tbl::WorldLayer;

use crate::terrain_material::{TextureCache, collect_textures, decode_layers, macro_tint, weights};

pub const SIDE: usize = 512;
/// The original maps are a little darker than the plain layer colours.
const BRIGHTNESS: f32 = 0.85;
type Pixel = [f32; 3];

pub struct Baker<'a> {
    index: &'a AssetIndex,
    layers: HashMap<u32, WorldLayer>,
    cache: Mutex<TextureCache>,
}

/// A layer texture shrunk to about one texel per metre.
pub(crate) struct Tiled {
    side: usize,
    texels: Vec<Pixel>,
    metres: f32,
}

impl Tiled {
    pub(crate) fn new(width: usize, height: usize, rgba: &[u8], metres: f32) -> Self {
        let side = (metres.round().max(1.0) as usize).next_power_of_two().min(64);
        let mut sum = vec![[0.0f32; 4]; side * side];
        for y in 0..height {
            for x in 0..width {
                let cell = &mut sum[(y * side / height) * side + x * side / width];
                for c in 0..3 {
                    cell[c] += f32::from(rgba[(y * width + x) * 4 + c]);
                }
                cell[3] += 1.0;
            }
        }
        let texels = sum.iter().map(|s| std::array::from_fn(|c| s[c] / s[3].max(1.0))).collect();
        Self { side, texels, metres }
    }

    pub(crate) fn at(&self, x: f32, z: f32) -> Pixel {
        let step = |v: f32| ((v / self.metres).rem_euclid(1.0) * self.side as f32) as usize % self.side;
        self.texels[step(z) * self.side + step(x)]
    }
}

impl<'a> Baker<'a> {
    pub fn new(index: &'a AssetIndex) -> Result<Self, String> {
        Ok(Self { index, layers: decode_layers(index)?, cache: Mutex::default() })
    }

    /// The tile seen from above, row by row.
    pub fn draw(&self, area: &RawArea) -> Vec<Pixel> {
        let (images, ..) = collect_textures(area, self.index, &self.layers, &self.cache);
        let tiled: HashMap<u32, Tiled> = images.iter()
            .map(|(&id, image)| {
                let metres = self.layers.get(&id).map_or(4.0, |l| l.meters_per_tile.max(0.5));
                (id, Tiled::new(image.width, image.height, &image.rgba, metres))
            })
            .collect();
        let grid = tile_heights(area);
        let height = |x: usize, z: usize| grid.heights[z.min(256) * 257 + x.min(256)];
        let mut out = vec![[90.0; 3]; SIDE * SIDE];
        for (i, pixel) in out.iter_mut().enumerate() {
            let (x, z) = (i % SIDE, i / SIDE);
            let Some(cell) = area.cells[z / 32 * 16 + x / 32].as_ref() else { continue };
            let (sx, sz) = ((x % 32) * 2, (z % 32) * 2);
            let ids = cell.layers().unwrap_or_default();
            let weight = weights(cell, sx, sz);
            let mut colour = [0.0; 3];
            let mut total = 0.0;
            for (id, w) in ids.iter().zip(weight) {
                if let Some(layer) = tiled.get(id) {
                    let texel = layer.at(x as f32 + 0.5, z as f32 + 0.5);
                    colour = std::array::from_fn(|c| colour[c] + texel[c] * w);
                    total += w;
                }
            }
            if total <= 0.001 {
                colour = [116.0; 3];
                total = 1.0;
            }
            // Light from the north west.
            let (gx, gz) = (x / 2, z / 2);
            let slope = (height(gx + 1, gz) - height(gx.saturating_sub(1), gz)
                + height(gx, gz + 1) - height(gx, gz.saturating_sub(1))) / 4.0;
            let shade = (1.0 + slope * 0.35).clamp(0.55, 1.35);
            let tint = macro_tint(cell, sx, sz);
            *pixel = std::array::from_fn(|c| (colour[c] / total * tint[c] * shade * BRIGHTNESS).clamp(0.0, 255.0));
        }
        draw_water(&mut out, &area.all_water_bodies(), &height);
        out
    }

    /// Bake `area_file` and write the `.tex` of the same name into `folder`.
    pub fn bake_file(&self, area_file: &Path, folder: &Path) -> Result<PathBuf, String> {
        let area = RawArea::from_path(area_file)?;
        let name = area_file.file_name().ok_or("no file name")?;
        let target = folder.join(name).with_extension("tex");
        std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        std::fs::write(&target, tex_file(&self.draw(&area)))
            .map_err(|e| format!("{}: {e}", target.display()))?;
        Ok(target)
    }

    /// Bake every full detail `.area` in `folder`. Returns how many.
    pub fn bake_folder(&self, folder: &Path) -> Result<usize, String> {
        let mut count = 0;
        for entry in std::fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))? {
            let path = entry.map_err(|e| e.to_string())?.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
            if name.ends_with(".area") && !name.contains("_low") && !name.ends_with(".new.area") {
                self.bake_file(&path, folder)?;
                count += 1;
            }
        }
        Ok(count)
    }
}

/// Bake the minimap, then let `tools/make_world_map.py` draw and register the
/// world map from it.
pub(crate) fn world_map(area_path: &str, index: Option<&AssetIndex>, zone: Option<u32>) -> Result<String, String> {
    let map = Path::new(area_path).parent().and_then(|p| p.file_name()).and_then(|n| n.to_str())
        .ok_or("Open a tile first.")?;
    let index = index.ok_or("Open a tile first.")?;
    let zone = zone.filter(|&z| z != 0).ok_or("The selected cell has no zone.")?;
    let game = crate::debug_client::folder().ok_or("No game folder (Game Folder button).")?;
    let tool = crate::debug_client::repository().ok_or("tools/ folder not found")?
        .join("tools").join("make_world_map.py");
    if game.file_name().is_none_or(|n| !n.eq_ignore_ascii_case("WildStarDebug")) {
        return Err("The world map tool writes to WildStarDebug only.".into());
    }
    Baker::new(index)?.bake_folder(&game.join("Map").join(map))?;
    let run = std::process::Command::new("python").arg(tool).arg(map).arg(zone.to_string())
        .env("PARAWORLD_GAME", &game)
        // Tables neither the game folder nor the server has come from the client files.
        .env("PARAWORLD_CLIENT_TABLES", index.resolve("DB/MapZone.tbl").and_then(|f| f.path.parent()).unwrap_or(Path::new("")))
        .output().map_err(|e| format!("python: {e}"))?;
    if run.status.success() {
        Ok(format!("World map of {map} written into {}. Restart the game through PlayWildStar.bat.", game.display()))
    } else {
        Err(String::from_utf8_lossy(&run.stderr).trim().to_string())
    }
}

/// Water vertices lie in world or tile coordinates; either way the tile is 512 m.
fn draw_water(out: &mut [Pixel], bodies: &[WaterBody], ground: &impl Fn(usize, usize) -> f32) {
    const WATER: Pixel = [22.0, 108.0, 100.0];
    for body in bodies {
        let origin = |axis: usize| (body.min[axis] + 0.01).div_euclid(512.0) * 512.0;
        let (ox, oz) = (origin(0), origin(2));
        for triangle in body.indices.chunks_exact(3) {
            let Some(p) = triangle.iter()
                .map(|&i| body.vertices.get(i as usize).map(|v| v.position))
                .collect::<Option<Vec<_>>>() else { continue };
            let p: Vec<[f32; 3]> = p.iter().map(|v| [v[0] - ox, v[1], v[2] - oz]).collect();
            let area = (p[1][0] - p[0][0]) * (p[2][2] - p[0][2]) - (p[2][0] - p[0][0]) * (p[1][2] - p[0][2]);
            if area.abs() < 1e-6 {
                continue;
            }
            let bound = |axis: usize, f: fn(f32, f32) -> f32| p.iter().map(|v| v[axis]).reduce(f).unwrap();
            let range = |axis| bound(axis, f32::min).max(0.0) as usize
                ..(bound(axis, f32::max).ceil().max(0.0) as usize).min(SIDE);
            for z in range(2) {
                for x in range(0) {
                    let at = [x as f32 + 0.5, z as f32 + 0.5];
                    let edge = |a: usize, b: usize| ((p[b][0] - p[a][0]) * (at[1] - p[a][2])
                        - (at[0] - p[a][0]) * (p[b][2] - p[a][2])) / area;
                    let (w2, w0, w1) = (edge(0, 1), edge(1, 2), edge(2, 0));
                    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                        continue;
                    }
                    let depth = w0 * p[0][1] + w1 * p[1][1] + w2 * p[2][1] - ground(x / 2, z / 2);
                    if depth > 0.0 {
                        let cover = (0.35 + depth * 0.12).min(0.88);
                        let pixel = &mut out[z * SIDE + x];
                        *pixel = std::array::from_fn(|c| pixel[c] + (WATER[c] - pixel[c]) * cover);
                    }
                }
            }
        }
    }
}

/// The client's `.tex`: a 112 byte header, then the mips from the smallest up.
pub fn tex_file(image: &[Pixel]) -> Vec<u8> {
    let mut mips = vec![image.to_vec()];
    let mut side = SIDE;
    while side > 1 {
        let big = mips.last().unwrap();
        side /= 2;
        let small = (0..side * side).map(|i| {
            let (x, y) = (i % side * 2, i / side * 2);
            std::array::from_fn(|c| [0, 1, side * 2, side * 2 + 1].iter()
                .map(|o| big[y * side * 2 + x + o][c]).sum::<f32>() / 4.0)
        }).collect();
        mips.push(small);
    }
    // Magic, version 3, width, height, depth, sides, mip count, format 13 (BC1).
    let mut out: Vec<u8> = [u32::from_le_bytes(*b"XFG\0"), 3, 512, 512, 1, 1, 10, 13]
        .iter().flat_map(|v| v.to_le_bytes()).collect();
    out.resize(112, 0);
    for (level, mip) in mips.iter().enumerate().rev() {
        let side = SIDE >> level;
        let blocks = side.div_ceil(4);
        for block in 0..blocks * blocks {
            let rgb = std::array::from_fn(|i| {
                let x = (block % blocks * 4 + i % 4).min(side - 1);
                let y = (block / blocks * 4 + i / 4).min(side - 1);
                mip[y * side + x].map(|v| v.round() as u8)
            });
            out.extend_from_slice(&bc1_encode(rgb));
        }
    }
    out
}

/// The "Bake Minimap" button: every saved tile of the open tile's map that lies
/// in the game folder. Returns a text once it has run.
pub fn button(ui: &mut bevy_egui::egui::Ui, area_path: &str, index: Option<&AssetIndex>,
    zone: Option<u32>) -> Option<String> {
    let id = bevy_egui::egui::Id::new("paraworld-minimap-report");
    let clicked = ui.button("Bake Minimap")
        .on_hover_text("Write the .tex map picture of every saved tile of this map (takes a moment)")
        .clicked();
    let world = ui.button("Bake World Map")
        .on_hover_text("The big map (key M) of an own map, for the zone of the selected cell")
        .clicked();
    let mut report = None;
    if world {
        let text = world_map(area_path, index, zone)
            .unwrap_or_else(|error| format!("World map: {error}"));
        ui.data_mut(|d| d.insert_temp(id, text.clone()));
        report = Some(text);
    }
    if clicked {
        let map = Path::new(area_path).parent().and_then(|p| p.file_name());
        let result = match (index, map.zip(crate::debug_client::folder())) {
            (Some(index), Some((map, game))) => {
                let folder = game.join("Map").join(map);
                Baker::new(index).and_then(|b| b.bake_folder(&folder)).and_then(|n| match n {
                    0 => Err("No saved tile of this map in the game folder yet.".into()),
                    n => Ok(format!("Minimap baked for {n} tile(s). Restart the game through PlayWildStar.bat.")),
                })
            }
            _ => Err("Open a tile first, and set the game folder.".into()),
        };
        let text = result.unwrap_or_else(|error| format!("Minimap: {error}"));
        ui.data_mut(|d| d.insert_temp(id, text.clone()));
        report = Some(text);
    }
    if let Some(text) = ui.data(|d| d.get_temp::<String>(id)) {
        ui.label(text);
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_has_the_layout_of_the_originals() {
        let tex = tex_file(&vec![[40.0, 80.0, 120.0]; SIDE * SIDE]);
        assert_eq!(tex.len(), 174_888);
        assert_eq!(&tex[..4], b"XFG\0");
        let image = wildstar_formats::tex::decode_tex(&tex, 512).unwrap();
        assert_eq!((image.width, image.height), (512, 512));
        assert!(image.rgba[0].abs_diff(40) < 9 && image.rgba[2].abs_diff(120) < 9);
    }

    /// `cargo test --release -p ParaWorldEditor real_minimap -- --ignored`: bakes a retail
    /// tile to MINIMAP_OUT, to compare with the original `.tex`.
    #[test]
    #[ignore]
    fn real_minimap_of_a_retail_tile() {
        use wildstar_formats::assets::AssetRoots;
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let index = AssetIndex::build(AssetRoots::discover(&root.join("WildStar/Client64").canonicalize().unwrap()).unwrap());
        let asset = index.resolve("map/eastern/eastern.363d.area").unwrap();
        let area = RawArea::from_path(&asset.path).unwrap();
        let water = area.all_water_bodies();
        println!("water bodies {} first min {:?}", water.len(), water.first().map(|b| b.min));
        let out = PathBuf::from(std::env::var("MINIMAP_OUT").unwrap());
        Baker::new(&index).unwrap().bake_file(&asset.path, &out).unwrap();
    }
}
