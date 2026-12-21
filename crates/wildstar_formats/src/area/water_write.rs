//! Water of terrain cells: the sub chunks `GtAW` (what is drawn) and `Psbw`
//! (the same mesh with a bounding box tree), one of each per cell.
//!
//! Both are `u32 surfaces`, then per surface an 80 byte header, the indices
//! (`GtAW`) or tree records (`Psbw`) and 72 byte vertices. Header: type, four
//! WorldWaterLayer ids, 1, draw parameters (zero in `Psbw`), shore line layer,
//! 1, counts at 0x40 and 0x44. The vertex float at 0x3C is water height minus
//! ground, so the surface may reach under the terrain.
use std::collections::BTreeMap;

use super::{AreaCell, BLOCK_SIZES, RawArea};

/// One sub chunk of a cell.
pub type Chunk = ([u8; 4], Vec<u8>);

const HEADER: usize = 80;
/// Quads per cell side: 4 m each.
const QUADS: usize = 8;

/// What a water surface looks like.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaterStyle {
    pub header: [u8; HEADER],
    pub weights: [u8; 4],
    pub colour: [u8; 4],
}

impl WaterStyle {
    /// `floats` are the eight header values from offset 0x18.
    fn new(kind: u32, layers: [u32; 4], floats: [f32; 8], shore: u32, weights: [u8; 4],
        colour: [u8; 4]) -> Self {
        let mut words = [0u32; HEADER / 4];
        words[0] = kind;
        words[1..5].copy_from_slice(&layers);
        words[5] = 1;
        for (word, value) in words[6..14].iter_mut().zip(floats) {
            *word = value.to_bits();
        }
        words[14] = shore;
        words[15] = 1;
        let mut header = [0; HEADER];
        for (bytes, word) in header.chunks_exact_mut(4).zip(words) {
            bytes.copy_from_slice(&word.to_le_bytes());
        }
        Self { header, weights, colour }
    }

    /// The most frequent surfaces of the shipped maps (measured on 1851).
    pub fn presets() -> [(&'static str, Self); 6] {
        [
            ("Pond (still)", Self::new(7, [114, 118, 119, 121],
                [0.3125, 0.0, 0.01, 10.0, 0.0, 0.0, 2.8319, 1.2695], 110, [213, 21, 8, 11], [254, 254, 254, 0])),
            ("Lake", Self::new(5, [112, 118, 119, 120],
                [0.625, 0.0, 0.01, 10.0, 0.0, 0.0, 1.5166, 0.4898], 111, [209, 22, 11, 13], [255; 4])),
            ("River, calm", Self::new(3, [84, 68, 59, 0],
                [0.234375, 0.0, 0.01, 10.0, 0.0, 0.0, 5.0, 0.1], 110, [44, 42, 168, 0], [254; 4])),
            ("River, roaring", Self::new(2, [59, 84, 0, 0],
                [0.3125, 0.0, 10.0, 0.0, 0.0, 0.0, 2.3273, 1.6594], 110, [188, 61, 0, 11], [254, 242, 189, 254])),
            ("Poison lake", Self::new(6, [126, 0, 0, 0],
                [0.3125, 0.0, 0.01, 10.0, 0.0, 0.0, 5.0, 0.1], 110, [254, 0, 0, 0], [254, 254, 254, 0])),
            ("Tar", Self::new(4, [79, 0, 0, 0],
                [1.171875, 0.0, 0.0, 10.0, 0.0, 0.0, 1.0, 0.015625], 0, [254, 0, 0, 0], [128, 128, 128, 0])),
        ]
    }

    /// Texture repeats per metre.
    fn scale(&self) -> f32 {
        f32::from_le_bytes(self.header[0x18..0x1c].try_into().unwrap())
    }
}

/// The new water of a cell.
#[derive(Debug, Clone, PartialEq)]
pub enum CellWater {
    Fill { height: f32, style: WaterStyle },
    /// A band along `samples` (world x, water level, z), with the texture
    /// running down it.
    River { samples: std::sync::Arc<Vec<[f32; 3]>>, half_width: f32, style: WaterStyle },
    /// Exactly these sub chunks; none removes the water.
    Chunks(Vec<Chunk>),
}

fn is_water(id: &[u8; 4]) -> bool {
    matches!(id, b"GtAW" | b"Psbw")
}

impl AreaCell {
    /// The water sub chunks as they are, to put them back later.
    pub fn water_chunks(&self) -> Vec<Chunk> {
        self.subchunks.iter().filter(|c| is_water(&c.id)).map(|c| (c.id, c.data.clone())).collect()
    }

    /// Height and style of the first water surface.
    pub fn water_style(&self) -> Option<(f32, WaterStyle)> {
        let body = self.water_bodies().into_iter().next()?;
        let vertex = body.vertices.first()?;
        let weights = vertex.raw[0x44..0x48].try_into().unwrap();
        let colour = vertex.raw[0x38..0x3c].try_into().unwrap();
        Some((vertex.position[1], WaterStyle { header: body.header, weights, colour }))
    }
}

/// World x/z of the low corner of `Name.ZZXX.area`.
pub fn tile_origin(path: &std::path::Path) -> Option<[f32; 2]> {
    let name = path.file_stem()?.to_str()?;
    let hex = name.rsplit('.').next().filter(|h| h.len() == 4)?;
    let at = |r: std::ops::Range<usize>| u8::from_str_radix(hex.get(r)?, 16).ok();
    Some([(f32::from(at(2..4)?) - 64.0) * 512.0, (f32::from(at(0..2)?) - 64.0) * 512.0])
}

/// Where a point lies along a river: distance from the start, distance beside
/// the middle line and the water level there.
pub fn along_river(samples: &[[f32; 3]], x: f32, z: f32) -> Option<(f32, f32, f32)> {
    let mut best: Option<(f32, f32, f32, f32)> = None;
    let mut run = 0.0;
    for pair in samples.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let (dx, dz) = (b[0] - a[0], b[2] - a[2]);
        let length = (dx * dx + dz * dz).sqrt();
        let t = (((x - a[0]) * dx + (z - a[2]) * dz) / (length * length).max(1e-6)).clamp(0.0, 1.0);
        let (ex, ez) = (x - a[0] - dx * t, z - a[2] - dz * t);
        let distance = ex * ex + ez * ez;
        if best.is_none_or(|b| distance < b.0) {
            // Left and right of the line get opposite signs.
            let side = if dx * (z - a[2]) - dz * (x - a[0]) < 0.0 { -1.0 } else { 1.0 };
            best = Some((distance, run + length * t, side, a[1] + (b[1] - a[1]) * t));
        }
        run += length;
    }
    best.map(|(distance, run, side, level)| (run, side * distance.sqrt(), level))
}

/// The two sub chunks for a flat surface at `height`, or `None` where the
/// ground of the whole cell is above it.
/// `surface_at` gives the water height and texture position at a world point,
/// and whether a quad centred there belongs to the water.
fn fill(blocks: &[Option<Vec<u8>>], origin: [f32; 2], quads: usize,
    surface_at: &dyn Fn(f32, f32) -> (f32, [f32; 2], bool), style: &WaterStyle)
    -> Result<Option<Vec<Chunk>>, String> {
    let ground = blocks[0].as_deref().ok_or("AREA: a cell without heights cannot hold water")?;
    // 19x19 samples every 2 m with one outside each edge.
    let ground = |x: usize, z: usize| {
        let at = ((z + 1) * 19 + x + 1) * 2;
        f32::from(u16::from_le_bytes([ground[at], ground[at + 1]]) & super::HEIGHT_MASK) * 0.125 - 2048.0
    };
    let step = 16 / quads;
    let mut ids = vec![vec![None::<u32>; quads + 1]; quads + 1];
    let mut points: Vec<(usize, usize)> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    for qz in 0..quads {
        for qx in 0..quads {
            let middle = [origin[0] + (qx * step + step / 2) as f32 * 2.0,
                origin[1] + (qz * step + step / 2) as f32 * 2.0];
            let (level, _, covered) = surface_at(middle[0], middle[1]);
            if !covered { continue; }
            let wet = (0..=step).any(|z| (0..=step).any(|x| ground(qx * step + x, qz * step + z) < level));
            if !wet {
                continue;
            }
            let mut corner = |x: usize, z: usize| *ids[z][x].get_or_insert_with(|| {
                points.push((x * step, z * step));
                points.len() as u32 - 1
            });
            let (a, b) = (corner(qx, qz), corner(qx + 1, qz));
            let (c, d) = (corner(qx, qz + 1), corner(qx + 1, qz + 1));
            indices.extend([a, b, c, c, b, d]);
        }
    }
    if indices.is_empty() {
        return Ok(None);
    }
    let position = |i: u32| {
        let (x, z) = points[i as usize];
        [origin[0] + x as f32 * 2.0, origin[1] + z as f32 * 2.0]
    };
    let mut vertices = Vec::with_capacity(points.len() * 72);
    for (i, &(x, z)) in points.iter().enumerate() {
        let [wx, wz] = position(i as u32);
        let (height, uv, _) = surface_at(wx, wz);
        // Position, normal, tangent, bitangent, uv.
        for value in [wx, height, wz, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, uv[0], uv[1]] {
            vertices.extend_from_slice(&value.to_le_bytes());
        }
        vertices.extend_from_slice(&style.colour);
        vertices.extend_from_slice(&(height - ground(x, z)).to_le_bytes());
        vertices.extend_from_slice(&0.0f32.to_le_bytes());
        vertices.extend_from_slice(&style.weights);
    }
    let mut triangles: Vec<[u32; 3]> = indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
    let mut records = Vec::new();
    tree(&mut triangles, &position, &mut records);

    let surface = |header: [u8; HEADER], first: u32, middle: &[u8]| {
        let mut header = header;
        header[0x40..0x44].copy_from_slice(&first.to_le_bytes());
        header[0x44..0x48].copy_from_slice(&(points.len() as u32).to_le_bytes());
        let mut data = 1u32.to_le_bytes().to_vec();
        data.extend_from_slice(&header);
        data.extend_from_slice(middle);
        data.extend_from_slice(&vertices);
        data
    };
    let index_bytes: Vec<u8> = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
    let mut plain = style.header;
    plain[0x18..0x40].fill(0);
    plain[0x48..].fill(0);
    Ok(Some(vec![
        (*b"GtAW", surface(style.header, indices.len() as u32, &index_bytes)),
        (*b"Psbw", surface(plain, records.len() as u32 / 24, &records)),
    ]))
}

/// Append the tree over `triangles`, parents before their children: nodes are
/// `min x, min z, max x, max z, child, child`, leaves `v0, v1, v2, 0, -1, -1`.
fn tree(triangles: &mut [[u32; 3]], position: &impl Fn(u32) -> [f32; 2], out: &mut Vec<u8>) {
    let at = out.len();
    out.resize(at + 24, 0);
    let words: [u32; 6] = if let [t] = triangles {
        [t[0], t[1], t[2], 0, u32::MAX, u32::MAX]
    } else {
        let (mut low, mut high) = ([f32::MAX; 2], [f32::MIN; 2]);
        for &i in triangles.iter().flatten() {
            let p = position(i);
            for k in 0..2 {
                low[k] = low[k].min(p[k]);
                high[k] = high[k].max(p[k]);
            }
        }
        let axis = usize::from(high[1] - low[1] > high[0] - low[0]);
        let centre = |t: &[u32; 3]| t.iter().map(|&i| position(i)[axis]).sum::<f32>();
        triangles.sort_by(|a, b| centre(a).total_cmp(&centre(b)));
        let (first, second) = triangles.split_at_mut(triangles.len() / 2);
        let left = (out.len() / 24) as u32;
        tree(first, position, out);
        let right = (out.len() / 24) as u32;
        tree(second, position, out);
        [low[0].to_bits(), low[1].to_bits(), high[0].to_bits(), high[1].to_bits(), left, right]
    };
    for (k, word) in words.into_iter().enumerate() {
        out[at + k * 4..at + k * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
}

impl RawArea {
    /// The file with the water of `changes` (cell index to water) replaced, and
    /// the number of cells that stayed dry because their ground is higher.
    /// Everything else is kept byte for byte.
    pub fn with_water(&self, origin: [f32; 2], changes: &BTreeMap<usize, CellWater>)
        -> Result<(Vec<u8>, usize), String> {
        if self.compressed {
            return Err("Water of _Low tiles cannot be edited".into());
        }
        let mut output = self.original.get(..8).ok_or("AREA: no file header")?.to_vec();
        let (mut done, mut dry) = (0, 0);
        for chunk in &self.chunks {
            output.extend_from_slice(&chunk.id);
            if &chunk.id != b"KNHC" && &chunk.id != b"CHNK" {
                output.extend_from_slice(&(chunk.data.len() as u32).to_le_bytes());
                output.extend_from_slice(&chunk.data);
                continue;
            }
            let input = chunk.data.as_slice();
            let mut rebuilt = Vec::with_capacity(input.len());
            let (mut pos, mut next) = (0, 0);
            while pos < input.len() {
                let word = input.get(pos..pos + 4).ok_or("AREA: cell header truncated")?;
                let word = u32::from_le_bytes(word.try_into().unwrap());
                let delta = word >> 24;
                let len = (word & 0x00ff_ffff) as usize;
                let cell = input.get(pos + 4..pos + 4 + len).ok_or("AREA: cell truncated")?;
                pos += 4 + len;
                let index = next + delta as usize;
                next = index + 1;
                let Some(change) = changes.get(&index) else {
                    rebuilt.extend_from_slice(&word.to_le_bytes());
                    rebuilt.extend_from_slice(cell);
                    continue;
                };
                let origin = [origin[0] + (index % 16) as f32 * 32.0, origin[1] + (index / 16) as f32 * 32.0];
                let cell = water_cell(cell, origin, change, &mut dry)?;
                let len = u32::try_from(cell.len()).ok().filter(|&n| n <= 0x00ff_ffff)
                    .ok_or("AREA: cell too large")?;
                rebuilt.extend_from_slice(&((delta << 24) | len).to_le_bytes());
                rebuilt.extend_from_slice(&cell);
                done += 1;
            }
            output.extend_from_slice(&(rebuilt.len() as u32).to_le_bytes());
            output.extend_from_slice(&rebuilt);
        }
        if done != changes.len() {
            return Err("AREA: an edited cell is not in the file".into());
        }
        Ok((output, dry))
    }
}

fn water_cell(cell: &[u8], origin: [f32; 2], change: &CellWater, dry: &mut usize)
    -> Result<Vec<u8>, String> {
    let head = cell.get(..4).ok_or("AREA: cell without flags")?;
    let flags = u32::from_le_bytes(head.try_into().unwrap());
    let mut blocks: [Option<Vec<u8>>; 32] = std::array::from_fn(|_| None);
    let mut pos = 4;
    for (bit, size) in BLOCK_SIZES.iter().enumerate() {
        if flags & (1 << bit) != 0 {
            blocks[bit] = Some(cell.get(pos..pos + size).ok_or("AREA: block truncated")?.to_vec());
            pos += size;
        }
    }
    let water = match change {
        CellWater::Chunks(chunks) => chunks.clone(),
        CellWater::Fill { height, style } => {
            let scale = style.scale();
            fill(&blocks, origin, QUADS, &|x, z| (*height, [x * scale, z * scale], true), style)?
                .unwrap_or_else(|| {
                    *dry += 1;
                    Vec::new()
                })
        }
        CellWater::River { samples, half_width, style } => {
            let scale = style.scale();
            let surface = |x: f32, z: f32| {
                let Some((run, side, level)) = along_river(samples, x, z) else { return (0.0, [0.0; 2], false) };
                // The textures scroll towards smaller u, which is downstream.
                (level, [-run * scale, side * scale], side.abs() <= *half_width)
            };
            // 2 m quads, so the band can follow bends.
            fill(&blocks, origin, 16, &surface, style)?.unwrap_or_else(|| {
                *dry += 1;
                Vec::new()
            })
        }
    };
    // Shipped cells order their sub chunks PORP, GtAW, Psbw, Druc.
    let mut out = cell[..pos].to_vec();
    let mut tail = &cell[pos..];
    let mut rest = Vec::new();
    while tail.len() >= 8 {
        let id: [u8; 4] = tail[..4].try_into().unwrap();
        let size = u32::from_le_bytes(tail[4..8].try_into().unwrap()) as usize;
        let Some(whole) = size.checked_add(8).and_then(|n| tail.get(..n)) else { break };
        if &id == b"PORP" {
            out.extend_from_slice(whole);
        } else if !is_water(&id) {
            rest.extend_from_slice(whole);
        }
        tail = &tail[whole.len()..];
    }
    for (id, data) in water {
        out.extend_from_slice(&id);
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
    }
    out.extend_from_slice(&rest);
    out.extend_from_slice(tail);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::area::builder::AreaBuilder;

    fn fill_cell(area: &RawArea, height: f32) -> (RawArea, usize) {
        let style = WaterStyle::presets()[0].1;
        let changes = BTreeMap::from([(17, CellWater::Fill { height, style })]);
        let (bytes, dry) = area.with_water([0.0, 0.0], &changes).unwrap();
        (RawArea::from_bytes(bytes).unwrap(), dry)
    }

    #[test]
    fn water_is_written_and_removed_again() {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let (wet, dry) = fill_cell(&area, 12.0);
        assert_eq!(dry, 0);
        let cell = wet.cells[17].as_ref().unwrap();
        let bodies = cell.water_bodies();
        assert_eq!((bodies.len(), bodies[0].vertices.len(), bodies[0].indices.len()), (1, 81, 384));
        assert_eq!(bodies[0].vertices[0].position, [32.0, 12.0, 32.0]);
        assert_eq!(f32::from_le_bytes(bodies[0].vertices[0].raw[0x3c..0x40].try_into().unwrap()), 2.0);
        assert_eq!(cell.water_style().unwrap(), (12.0, WaterStyle { header: bodies[0].header,
            ..WaterStyle::presets()[0].1 }));
        // The tree has one leaf per triangle and reaches all of them.
        let psbw = &cell.water_chunks()[1].1;
        assert_eq!(u32::from_le_bytes(psbw[4 + 0x40..4 + 0x44].try_into().unwrap()), 2 * 128 - 1);
        assert_eq!(psbw.len(), 4 + 80 + 24 * 255 + 72 * 81);
        // A river from 12 m down to 11 m across cell 17, whose corner is (32, 32).
        let (origin, style) = ([0.0_f32, 0.0_f32], WaterStyle::presets()[0].1);
        let samples = std::sync::Arc::new(vec![[origin[0] + 32.0, 12.0, origin[1] + 48.0],
            [origin[0] + 64.0, 11.0, origin[1] + 48.0]]);
        let river = BTreeMap::from([(17, CellWater::River { samples, half_width: 6.0, style })]);
        let flowing = RawArea::from_bytes(area.with_water(origin, &river).unwrap().0).unwrap();
        let body = flowing.cells[17].as_ref().unwrap().water_bodies().into_iter().next().unwrap();
        let heights: Vec<f32> = body.vertices.iter().map(|v| v.position[1]).collect();
        assert!(heights.iter().all(|h| (11.0..=12.0).contains(h)));
        assert!(heights.iter().any(|&h| h > 11.9) && heights.iter().any(|&h| h < 11.1));
        assert!(body.vertices.iter().all(|v| (v.position[2] - origin[1] - 48.0).abs() <= 9.0));

        let removed = BTreeMap::from([(17, CellWater::Chunks(Vec::new()))]);
        assert_eq!(wet.with_water([0.0, 0.0], &removed).unwrap().0, area.original);
    }

    #[test]
    fn ground_above_the_water_leaves_the_cell_dry() {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let (after, dry) = fill_cell(&area, 9.0);
        assert_eq!(dry, 1);
        assert_eq!(after.original, area.original);
    }

    /// Needs WATER_AREA: a shipped tile with water.
    #[test]
    #[ignore]
    fn real_tile_keeps_its_bytes_when_its_water_is_written_back() {
        let area = RawArea::from_path(std::path::Path::new(&std::env::var("WATER_AREA").unwrap())).unwrap();
        let changes: BTreeMap<usize, CellWater> = area.cells.iter().flatten()
            .filter(|c| !c.water_chunks().is_empty())
            .map(|c| (c.index, CellWater::Chunks(c.water_chunks()))).collect();
        assert!(!changes.is_empty());
        assert_eq!(area.with_water([0.0, 0.0], &changes).unwrap().0, area.original);
        println!("{} water cells unchanged", changes.len());
    }

    #[test]
    fn the_file_name_gives_the_tile_position() {
        let origin = tile_origin(std::path::Path::new("x/Test.3f41.area"));
        assert_eq!(origin, Some([512.0, -512.0]));
    }
}
