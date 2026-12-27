//! A whole tile from plain rasters: heights, texture weights, colour, clutter, water and objects.
//! For maps that are made by a program instead of by hand (`area_bake`).
use std::collections::BTreeMap;
use std::sync::Arc;

use super::prop_write::PropRecord;
use super::texture_write::{bc1_encode, encode_weight_block, nibbles_for_rgba};
use super::water_write::{CellWater, WaterStyle};
use super::{AreaProp, RawArea};

const MAGIC: &[u8; 4] = b"PWB1";
/// Heights every 2 m with one point beyond each edge.
pub const HEIGHTS: usize = 259;
const SIDE: usize = 65;
const MASK: usize = 64;
const BLOCKS: usize = 17;

/// Water of one cell: which of `WaterStyle::presets` and the level at 9 by 9 points.
pub struct Water {
    pub cell: usize,
    pub style: usize,
    pub levels: Vec<f32>,
}

/// Everything goes cell by cell (16 by 16, z outermost), and inside a cell row by row.
pub struct TileRaster {
    /// Tile numbers as in the file name; 64, 64 begins at the world's origin.
    pub tile: [i32; 2],
    pub heights: Vec<f32>,
    pub layers: Vec<[u32; 4]>,
    /// 65 by 65 points of four weights, each point adding up to 255.
    pub weights: Vec<u8>,
    /// 65 by 65 points of RGB, 127 leaves the texture as it is.
    pub colours: Vec<u8>,
    /// 64 by 64 points: 0x20 keeps plants away.
    pub flags: Vec<u8>,
    /// 64 by 64 points: two bits per texture, which plant set grows.
    pub plants: Vec<u8>,
    pub water: Vec<Water>,
}

/// An object to be placed, in world coordinates.
pub struct Placed {
    pub model: String,
    pub position: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: f32,
    /// How far it reaches from its position.
    pub reach: f32,
}

struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn take(&mut self, bytes: usize) -> Result<&'a [u8], String> {
        let (now, rest) = self.0.split_at_checked(bytes).ok_or("tile raster: the file is too short")?;
        self.0 = rest;
        Ok(now)
    }
    fn words(&mut self, count: usize) -> Result<Vec<u32>, String> {
        Ok(self.take(count * 4)?.chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect())
    }
    fn floats(&mut self, count: usize) -> Result<Vec<f32>, String> {
        Ok(self.words(count)?.into_iter().map(f32::from_bits).collect())
    }
}

impl TileRaster {
    pub fn read(bytes: &[u8]) -> Result<Self, String> {
        let mut input = Input(bytes);
        if input.take(4)? != MAGIC { return Err("tile raster: not a PWB1 file".into()); }
        let head = input.words(3)?;
        let tile = [head[0] as i32, head[1] as i32];
        let raster = Self {
            tile,
            heights: input.floats(HEIGHTS * HEIGHTS)?,
            layers: input.words(256 * 4)?.chunks_exact(4).map(|l| [l[0], l[1], l[2], l[3]]).collect(),
            weights: input.take(256 * SIDE * SIDE * 4)?.to_vec(),
            colours: input.take(256 * SIDE * SIDE * 3)?.to_vec(),
            flags: input.take(256 * MASK * MASK)?.to_vec(),
            plants: input.take(256 * MASK * MASK)?.to_vec(),
            water: (0..head[2]).map(|_| {
                let of = input.words(2)?;
                Ok(Water { cell: of[0] as usize, style: of[1] as usize, levels: input.floats(81)? })
            }).collect::<Result<_, String>>()?,
        };
        if !input.0.is_empty() { return Err("tile raster: data after the end".into()); }
        Ok(raster)
    }

    fn cell(&self, cell: usize) -> Result<Vec<u8>, String> {
        let (cx, cz) = (cell % 16, cell / 16);
        let mut heights = Vec::with_capacity(722);
        for z in 0..19 {
            for x in 0..19 {
                let height = self.heights[(cz * 16 + z) * HEIGHTS + cx * 16 + x];
                if !(-2048.0..=2047.875).contains(&height) { return Err(format!("tile raster: height {height} in cell {cell}")); }
                heights.extend_from_slice(&(((height + 2048.0) * 8.0).round() as u16).to_le_bytes());
            }
        }
        let points = SIDE * SIDE;
        let weights = &self.weights[cell * points * 4..][..points * 4];
        let colours = &self.colours[cell * points * 3..][..points * 3];
        let weight = |i: usize| -> [u8; 4] { weights[i * 4..i * 4 + 4].try_into().unwrap() };
        let colour = |i: usize| -> [u8; 3] { colours[i * 3..i * 3 + 3].try_into().unwrap() };
        let mut nibbles = Vec::with_capacity(points * 2);
        let mut rgb565 = Vec::with_capacity(points * 2);
        for i in 0..points {
            let w = weight(i);
            if w.iter().map(|&w| u32::from(w)).sum::<u32>() != 255 { return Err(format!("tile raster: weights in cell {cell} do not add up to 255")); }
            nibbles.extend_from_slice(&nibbles_for_rgba(w).to_le_bytes());
            rgb565.extend_from_slice(&super::color_write::encode_rgb565(&colour(i)).to_le_bytes());
        }
        let (mut tint, mut base, mut correction) = (Vec::new(), Vec::new(), Vec::new());
        for bz in 0..BLOCKS {
            for bx in 0..BLOCKS {
                let at = |i: usize| (bz * 4 + i / 4).min(SIDE - 1) * SIDE + (bx * 4 + i % 4).min(SIDE - 1);
                let target = std::array::from_fn(|i| { let w = weight(at(i)); [w[0], w[1], w[2]].map(|w| f32::from(w) / 255.0) });
                let (b, c) = encode_weight_block(&target, true);
                base.extend_from_slice(&b);
                correction.extend_from_slice(&c);
                tint.extend_from_slice(&[0xFF; 8]);
                tint.extend_from_slice(&bc1_encode(std::array::from_fn(|i| colour(at(i)))));
            }
        }
        let layers: Vec<u8> = self.layers[cell].iter().flat_map(|id| id.to_le_bytes()).collect();
        let masks = |all: &[u8]| all[cell * MASK * MASK..][..MASK * MASK].to_vec();
        let blocks = [(0, heights), (1, layers), (2, nibbles), (3, rgb565), (13, tint), (16, masks(&self.flags)),
            (17, base), (18, correction), (27, masks(&self.plants))];
        let mut out = blocks.iter().fold(0u32, |f, b| f | 1 << b.0).to_le_bytes().to_vec();
        for (_, block) in blocks { out.extend(block); }
        Ok(out)
    }

    /// The tile as an AREA file with these objects.
    pub fn build(&self, objects: &[Placed]) -> Result<Vec<u8>, String> {
        let mut cells = Vec::new();
        for cell in 0..256 {
            let bytes = self.cell(cell)?;
            cells.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
            cells.extend(bytes);
        }
        let mut out = b"aera\0\0\0\0KNHC".to_vec();
        out.extend_from_slice(&(cells.len() as u32).to_le_bytes());
        out.extend(cells);

        let [x, z] = self.tile;
        let presets = WaterStyle::presets();
        let mut water: BTreeMap<usize, Vec<CellWater>> = BTreeMap::new();
        for w in &self.water {
            let style = presets.get(w.style).ok_or("tile raster: unknown water")?.1;
            water.entry(w.cell).or_default().push(CellWater::Levels { levels: Arc::new(w.levels.clone()), style });
        }
        if !water.is_empty() {
            let steps = water.into_iter().map(|(cell, steps)| (cell, CellWater::Steps(steps))).collect();
            out = RawArea::from_bytes(out)?.with_water([(x - 64) as f32 * 512.0, (z - 64) as f32 * 512.0], &steps)?.0;
        }
        if !objects.is_empty() {
            let home = (z * 128 + x) as u32 & 0x3FFF;
            let records: Vec<PropRecord> = objects.iter().enumerate().map(|(i, o)| {
                let mut raw_record = [0; 104];
                raw_record[..4].copy_from_slice(&(((i as u32 + 1) << 14) | home).to_le_bytes());
                let [px, _, pz] = o.position;
                PropRecord {
                    prop: AreaProp { index: i, model_path: Some(o.model.clone()), scale: o.scale, rotation_xyzw: o.rotation,
                        position_xyz: o.position, tint: 0x7F7F7F, name_offset: 0, raw_record, extra: Vec::new() },
                    bounds: Some([px - o.reach, pz - o.reach, px + o.reach, pz + o.reach]),
                }
            }).collect();
            out = RawArea::from_bytes(out)?.with_props(&records, [x * 16, z * 16])?;
        }
        if RawArea::from_bytes(out.clone())?.cell_count() != 256 { return Err("tile raster: the tile did not read back".into()); }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tile_reads_back_as_it_was_given() {
        let points = 256 * SIDE * SIDE;
        let mut weights = vec![0; points * 4];
        for (i, w) in weights.chunks_exact_mut(4).enumerate() { if i % SIDE < 32 { w[0] = 255 } else { w[1] = 55; w[3] = 200 } }
        let mut levels = vec![6.0; 81];
        levels[80] = f32::NAN;
        let tile = TileRaster {
            tile: [64, 65],
            heights: (0..HEIGHTS * HEIGHTS).map(|i| (i % HEIGHTS) as f32 * 0.125 - 1.0).collect(),
            layers: vec![[1_000_001, 7, 0, 9]; 256], weights, colours: vec![127; points * 3],
            flags: vec![0x20; 256 * 4096], plants: vec![1; 256 * 4096],
            water: vec![Water { cell: 1, style: 2, levels }],
        };
        let object = Placed { model: "res://a/tree.tscn".into(), position: [100.0, 5.0, 700.0], rotation: [0.0, 0.0, 0.0, 1.0], scale: 1.5, reach: 3.0 };
        let area = RawArea::from_bytes(tile.build(&[object]).unwrap()).unwrap();
        let cell = area.cells[1].as_ref().unwrap();
        // Point 0 of the raster lies 2 m before the tile.
        assert_eq!(cell.height(0, 0), Some(16.0 * 0.125 + 0.125 - 1.0));
        assert_eq!(cell.layers(), Some([1_000_001, 7, 0, 9]));
        let w = cell.gpu_weights(50, 10).unwrap();
        assert!((w[1] - 55.0 / 255.0).abs() < 0.03 && (w[3] - 200.0 / 255.0).abs() < 0.04, "{w:?}");
        let water = cell.water_surfaces();
        assert_eq!(water.len(), 1);
        assert_eq!(water[0].indices.len(), 63 * 6);
        assert_eq!(water[0].height_at(40.0, 514.0), Some(6.0));
        let props = area.prop_placements().unwrap();
        assert_eq!((props.len(), props[0].model_path.as_deref(), props[0].scale), (1, Some("res://a/tree.tscn"), 1.5));
    }
}
