//! Water of terrain cells: the sub chunks `GtAW` (what is drawn) and `Psbw`
//! (the same mesh with a bounding box tree), one of each per cell.
//!
//! Both are `u32 surfaces`, then per surface an 80 byte header, the indices
//! (`GtAW`) or tree records (`Psbw`) and 72 byte vertices. Header: type, four
//! WorldWaterLayer ids, 1, draw parameters (zero in `Psbw`), shore line layer,
//! 1, counts at 0x40 and 0x44. The vertex float at 0x3C is water height minus
//! ground, so the surface may reach under the terrain.
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use super::{AreaCell, BLOCK_SIZES, RawArea};

/// One sub chunk of a cell.
pub type Chunk = ([u8; 4], Vec<u8>);
/// Points of the world every 2 m.
pub type Points = HashSet<(i32, i32)>;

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
    /// running down it. Each sample has its own distance to the banks.
    River { samples: Arc<Vec<[f32; 3]>>, half_widths: Arc<Vec<f32>>, style: WaterStyle },
    /// Flat water over chosen ground only, given as 2 m points of the world.
    Area { inside: Arc<Points>, height: f32, style: WaterStyle },
    /// The level at every 4 m point of the cell, 9 by 9 and z outermost. A quad with a
    /// point that is not a number stays dry. Joins what is there before it.
    Levels { levels: Arc<Vec<f32>>, style: WaterStyle },
    /// After others in `Steps`: take the water away over these points.
    Cut(Arc<Points>),
    /// After others in `Steps`: give these surfaces of the cell another look, or
    /// take them away.
    Surfaces { which: Vec<usize>, style: Option<WaterStyle> },
    /// After others in `Steps`: these surfaces, given in world positions. With
    /// `cut` all water over the points gives way to them, else only what they cover.
    Lay { surfaces: Arc<Vec<Surface>>, cut: Option<Arc<Points>> },
    /// One after the other. An area takes the place of the water before it; a
    /// river only runs where there is none yet, so it ends at the lake it meets.
    Steps(Vec<CellWater>),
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

    /// The water surfaces of the cell with their triangles.
    pub fn water_surfaces(&self) -> Vec<Surface> { surfaces(&self.water_chunks()) }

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
    nearest(samples, x, z).map(|(run, side, level, ..)| (run, side, level))
}

/// The same with the sample before that place and the share to the next.
fn nearest(samples: &[[f32; 3]], x: f32, z: f32) -> Option<(f32, f32, f32, usize, f32)> {
    let mut best: Option<(f32, f32, f32, f32, usize, f32)> = None;
    let mut run = 0.0;
    for (i, pair) in samples.windows(2).enumerate() {
        let (a, b) = (pair[0], pair[1]);
        let (dx, dz) = (b[0] - a[0], b[2] - a[2]);
        let length = (dx * dx + dz * dz).sqrt();
        let t = (((x - a[0]) * dx + (z - a[2]) * dz) / (length * length).max(1e-6)).clamp(0.0, 1.0);
        let (ex, ez) = (x - a[0] - dx * t, z - a[2] - dz * t);
        let distance = ex * ex + ez * ez;
        if best.is_none_or(|b| distance < b.0) {
            // Left and right of the line get opposite signs.
            let side = if dx * (z - a[2]) - dz * (x - a[0]) < 0.0 { -1.0 } else { 1.0 };
            best = Some((distance, run + length * t, side, a[1] + (b[1] - a[1]) * t, i, t));
        }
        run += length;
    }
    best.map(|(distance, run, side, level, i, t)| (run, side * distance.sqrt(), level, i, t))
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
            let middle = [origin[0] + (qx * 2 * step + step) as f32,
                origin[1] + (qz * 2 * step + step) as f32];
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
    let mut vertices = Vec::with_capacity(points.len() * 72);
    for &(x, z) in &points {
        let [wx, wz] = [origin[0] + x as f32 * 2.0, origin[1] + z as f32 * 2.0];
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
    Ok(Some(chunks_of(&Surface { header: style.header, indices, vertices })))
}

const VERTEX: usize = 72;

/// A surface as it is drawn: its header, triangles and 72 byte vertices.
#[derive(Debug, Clone, PartialEq)]
pub struct Surface {
    pub header: [u8; HEADER],
    pub indices: Vec<u32>,
    pub vertices: Vec<u8>,
}

/// The point of the 2 m grid nearest to a place.
fn point(x: f32, z: f32) -> (i32, i32) { ((x / 2.0).round() as i32, (z / 2.0).round() as i32) }

impl Surface {
    /// Every vertex put elsewhere with `place`, its normal and tangents with `turn`.
    /// `mirrored` keeps the front of the triangles in front.
    pub fn moved(&self, place: &dyn Fn([f32; 3]) -> [f32; 3], turn: &dyn Fn([f32; 3]) -> [f32; 3], mirrored: bool) -> Self {
        let mut out = self.clone();
        for vertex in out.vertices.chunks_exact_mut(VERTEX) {
            for at in [0, 12, 24, 36] {
                let from: [f32; 3] = std::array::from_fn(|i| f32::from_le_bytes(vertex[at + i * 4..][..4].try_into().unwrap()));
                let to = if at == 0 { place(from) } else { turn(from) };
                for (i, v) in to.into_iter().enumerate() { vertex[at + i * 4..][..4].copy_from_slice(&v.to_le_bytes()); }
            }
        }
        if mirrored { for t in out.indices.chunks_exact_mut(3) { t.swap(1, 2); } }
        out
    }

    /// Only the triangles whose middle lies over ground that `keep` takes.
    pub fn over(&self, keep: &dyn Fn((i32, i32)) -> bool) -> Option<Self> { self.only(&|x, z| keep(point(x, z))) }

    /// Height of the surface at a place, `None` beside it.
    pub fn height_at(&self, x: f32, z: f32) -> Option<f32> {
        self.indices.chunks_exact(3).find_map(|t| {
            let p = [t[0], t[1], t[2]].map(|i| self.position(i));
            let area = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
            let whole = area(p[0], p[1], p[2]);
            if whole.abs() < 1e-4 { return None; }
            let shares = [area([x, z], p[1], p[2]), area(p[0], [x, z], p[2]), area(p[0], p[1], [x, z])].map(|a| a / whole);
            shares.iter().all(|&s| s >= -1e-3).then(|| (0..3).map(|i| shares[i] * self.float(t[i], 4)).sum())
        })
    }

    /// Low and high x/z of all vertices.
    pub fn bounds(&self) -> ([f32; 2], [f32; 2]) {
        (0..(self.vertices.len() / VERTEX) as u32).map(|i| self.position(i))
            .fold(([f32::MAX; 2], [f32::MIN; 2]), |(a, b), p| ([a[0].min(p[0]), a[1].min(p[1])], [b[0].max(p[0]), b[1].max(p[1])]))
    }

    /// The triangles in centimetres with the type of the water, to compare surfaces.
    pub fn triangles(&self) -> Vec<(u32, [[i32; 3]; 3])> {
        let kind = u32::from_le_bytes(self.header[..4].try_into().unwrap());
        self.indices.chunks_exact(3).map(|t| {
            let mut t = [t[0], t[1], t[2]].map(|i| [0, 4, 8].map(|at| (self.float(i, at) * 100.0).round() as i32));
            t.sort_unstable();
            (kind, t)
        }).collect()
    }

    /// The part inside a cell whose low corner is `low`: triangles that cross
    /// its border are cut there, so each cell answers for its own ground.
    fn clipped(&self, low: [f32; 2]) -> Option<Self> {
        const EDGE: f32 = 1e-3;
        let mut out = Self { header: self.header, indices: Vec::new(), vertices: Vec::new() };
        let mut ids = BTreeMap::new();
        for t in self.indices.chunks_exact(3) {
            let mut shape: Vec<Vec<u8>> = t.iter().map(|&i| self.vertices[i as usize * VERTEX..][..VERTEX].to_vec()).collect();
            for (at, border, sign) in [(0, low[0], 1.0), (0, low[0] + 32.0, -1.0), (8, low[1], 1.0), (8, low[1] + 32.0, -1.0)] {
                let inside = |v: &[u8]| (f32::from_le_bytes(v[at..at + 4].try_into().unwrap()) - border) * sign;
                let whole = std::mem::take(&mut shape);
                for (i, a) in whole.iter().enumerate() {
                    let b = &whole[(i + 1) % whole.len()];
                    let (da, db) = (inside(a), inside(b));
                    if da >= -EDGE { shape.push(a.clone()); }
                    if (da > EDGE && db < -EDGE) || (da < -EDGE && db > EDGE) { shape.push(between(a, b, da / (da - db))); }
                }
            }
            if shape.len() < 3 { continue; }
            let corners: Vec<u32> = shape.into_iter().map(|vertex| {
                let next = ids.len() as u32;
                *ids.entry(vertex.clone()).or_insert_with(|| { out.vertices.extend_from_slice(&vertex); next })
            }).collect();
            for i in 1..corners.len() - 1 {
                let t = [corners[0], corners[i], corners[i + 1]];
                let p = t.map(|i| out.position(i));
                let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[1][1] - p[0][1]) * (p[2][0] - p[0][0]);
                if area.abs() > 1e-3 { out.indices.extend(t); }
            }
        }
        (!out.indices.is_empty()).then_some(out)
    }

    fn float(&self, vertex: u32, at: usize) -> f32 {
        let at = vertex as usize * VERTEX + at;
        f32::from_le_bytes(self.vertices[at..at + 4].try_into().unwrap())
    }
    fn position(&self, vertex: u32) -> [f32; 2] { [self.float(vertex, 0), self.float(vertex, 8)] }

    fn covers(&self, x: f32, z: f32) -> bool {
        self.indices.chunks_exact(3).any(|t| {
            let p = [self.position(t[0]), self.position(t[1]), self.position(t[2])];
            let side = |a: [f32; 2], b: [f32; 2]| (b[0] - a[0]) * (z - a[1]) - (b[1] - a[1]) * (x - a[0]);
            let sides = [side(p[0], p[1]), side(p[1], p[2]), side(p[2], p[0])];
            sides.iter().all(|&s| s >= -1e-3) || sides.iter().all(|&s| s <= 1e-3)
        })
    }

    /// Only the triangles whose middle is kept, or `None` without any.
    fn only(&self, keep: &dyn Fn(f32, f32) -> bool) -> Option<Self> {
        self.pick(&|p| keep(p.iter().map(|p| p[0]).sum::<f32>() / 3.0, p.iter().map(|p| p[1]).sum::<f32>() / 3.0))
    }

    fn pick(&self, keep: &dyn Fn(&[[f32; 2]; 3]) -> bool) -> Option<Self> {
        let mut ids = BTreeMap::new();
        let mut out = Self { header: self.header, indices: Vec::new(), vertices: Vec::new() };
        for t in self.indices.chunks_exact(3) {
            let p = [self.position(t[0]), self.position(t[1]), self.position(t[2])];
            if !keep(&p) { continue; }
            for &i in t {
                let next = ids.len() as u32;
                let id = *ids.entry(i).or_insert(next);
                if id == next { out.vertices.extend_from_slice(&self.vertices[i as usize * VERTEX..][..VERTEX]); }
                out.indices.push(id);
            }
        }
        (!out.indices.is_empty()).then_some(out)
    }

    /// Write the depth of the water over `ground` (height at a world place).
    fn sink(&mut self, ground: &dyn Fn(f32, f32) -> f32) {
        for vertex in self.vertices.chunks_exact_mut(VERTEX) {
            let float = |at: usize| f32::from_le_bytes(vertex[at..at + 4].try_into().unwrap());
            let depth = float(4) - ground(float(0), float(8));
            vertex[0x3c..0x40].copy_from_slice(&depth.to_le_bytes());
        }
    }

    fn restyle(&mut self, style: &WaterStyle) {
        let old = f32::from_le_bytes(self.header[0x18..0x1c].try_into().unwrap());
        let ratio = if old.abs() > 1e-6 { style.scale() / old } else { 1.0 };
        self.header = style.header;
        for vertex in self.vertices.chunks_exact_mut(VERTEX) {
            for at in [48, 52] {
                let uv = f32::from_le_bytes(vertex[at..at + 4].try_into().unwrap()) * ratio;
                vertex[at..at + 4].copy_from_slice(&uv.to_le_bytes());
            }
            vertex[0x38..0x3c].copy_from_slice(&style.colour);
            vertex[0x44..0x48].copy_from_slice(&style.weights);
        }
    }
}

/// The vertex at `share` of the way from `a` to `b`.
fn between(a: &[u8], b: &[u8], share: f32) -> Vec<u8> {
    let mut out = a.to_vec();
    for at in (0..VERTEX).step_by(4) {
        if matches!(at, 0x38 | 0x44) {
            for i in at..at + 4 { out[i] = (f32::from(a[i]) + (f32::from(b[i]) - f32::from(a[i])) * share).round() as u8; }
        } else {
            let float = |v: &[u8]| f32::from_le_bytes(v[at..at + 4].try_into().unwrap());
            out[at..at + 4].copy_from_slice(&(float(a) + (float(b) - float(a)) * share).to_le_bytes());
        }
    }
    out
}

/// The surfaces of a cell. Damaged ones are left out.
fn surfaces(chunks: &[Chunk]) -> Vec<Surface> {
    let mut out = Vec::new();
    for (_, data) in chunks.iter().filter(|c| &c.0 == b"GtAW") {
        let word = |at: usize| data.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()));
        let mut at = 4;
        for _ in 0..word(0).unwrap_or(0) {
            let (Some(indices), Some(vertices)) = (word(at + 0x40), word(at + 0x44)) else { break };
            let (first, second) = (at + HEADER, at + HEADER + indices as usize * 4);
            let end = second + vertices as usize * VERTEX;
            if end > data.len() { break; }
            let indices: Vec<u32> = data[first..second].chunks_exact(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
            if indices.iter().all(|&i| i < vertices) {
                out.push(Surface { header: data[at..first].try_into().unwrap(), indices, vertices: data[second..end].to_vec() });
            }
            at = end;
        }
    }
    out
}

/// Surfaces that look the same become one.
fn merged(surfaces: Vec<Surface>) -> Vec<Surface> {
    let mut out: Vec<Surface> = Vec::new();
    for surface in surfaces {
        // Without the counts.
        let look = |s: &Surface| (s.header[..0x40].to_vec(), s.header[0x48..].to_vec());
        match out.iter_mut().find(|o| look(o) == look(&surface)) {
            Some(first) => {
                let shift = (first.vertices.len() / VERTEX) as u32;
                first.indices.extend(surface.indices.iter().map(|i| i + shift));
                first.vertices.extend(surface.vertices);
            }
            None => out.push(surface),
        }
    }
    out
}

/// Several surfaces in one pair of sub chunks.
fn joined(surfaces: &[Surface]) -> Vec<Chunk> {
    if surfaces.is_empty() { return Vec::new(); }
    let mut out: Vec<Chunk> = [*b"GtAW", *b"Psbw"].map(|id| (id, (surfaces.len() as u32).to_le_bytes().to_vec())).into();
    for surface in surfaces {
        for (all, one) in out.iter_mut().zip(chunks_of(surface)) { all.1.extend_from_slice(&one.1[4..]); }
    }
    out
}

fn chunks_of(from: &Surface) -> Vec<Chunk> {
    let Surface { header, indices, vertices } = from;
    let position = |i: u32| from.position(i);
    let mut triangles: Vec<[u32; 3]> = indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect();
    let mut records = Vec::new();
    tree(&mut triangles, &position, &mut records);

    let surface = |header: [u8; HEADER], first: u32, middle: &[u8]| {
        let mut header = header;
        header[0x40..0x44].copy_from_slice(&first.to_le_bytes());
        header[0x44..0x48].copy_from_slice(&((vertices.len() / VERTEX) as u32).to_le_bytes());
        let mut data = 1u32.to_le_bytes().to_vec();
        data.extend_from_slice(&header);
        data.extend_from_slice(middle);
        data.extend_from_slice(vertices);
        data
    };
    let index_bytes: Vec<u8> = indices.iter().flat_map(|i| i.to_le_bytes()).collect();
    let mut plain = *header;
    plain[0x18..0x40].fill(0);
    plain[0x48..].fill(0);
    vec![
        (*b"GtAW", surface(*header, indices.len() as u32, &index_bytes)),
        (*b"Psbw", surface(plain, records.len() as u32 / 24, &records)),
    ]
}

/// The water sub chunks a cell gets. `before` is what the steps up to now made.
fn water_of(blocks: &[Option<Vec<u8>>], origin: [f32; 2], change: &CellWater, before: Vec<Chunk>, dry: &mut usize)
    -> Result<Vec<Chunk>, String> {
    let mut wet = |chunks: Option<Vec<Chunk>>| chunks.unwrap_or_else(|| {
        *dry += 1;
        Vec::new()
    });
    Ok(match change {
        CellWater::Chunks(chunks) => chunks.clone(),
        CellWater::Fill { height, style } => {
            let scale = style.scale();
            wet(fill(blocks, origin, QUADS, &|x, z| (*height, [x * scale, z * scale], true), style)?)
        }
        CellWater::Levels { levels, style } => {
            const SIDE: usize = QUADS + 1;
            if levels.len() != SIDE * SIDE { return Err("AREA: water levels need 9 by 9 points".into()); }
            let scale = style.scale();
            let surface = |x: f32, z: f32| {
                let [u, v] = [(x - origin[0]) / 4.0, (z - origin[1]) / 4.0].map(|v| v.clamp(0.0, QUADS as f32));
                let (ix, iz) = ((u as usize).min(QUADS - 1), (v as usize).min(QUADS - 1));
                let quad = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(dx, dz)| levels[(iz + dz) * SIDE + ix + dx]);
                let at = levels[v.round() as usize * SIDE + u.round() as usize];
                // Asked for the middle of a quad: its highest corner decides whether it is wet.
                let middle = (u.fract() - 0.5).abs() < 0.1 && (v.fract() - 0.5).abs() < 0.1;
                let level = if middle { quad.into_iter().fold(f32::MIN, f32::max) } else { at };
                (level, [x * scale, z * scale], quad.iter().all(|q| q.is_finite()))
            };
            let mut all = surfaces(&before);
            all.extend(surfaces(&wet(fill(blocks, origin, QUADS, &surface, style)?)));
            joined(&all)
        }
        CellWater::Area { inside, height, style } => {
            let scale = style.scale();
            // A quad belongs to it with any of its nine points.
            let covered = |x: f32, z: f32| {
                let (x, z) = ((x / 2.0).round() as i32, (z / 2.0).round() as i32);
                (-1..=1).any(|dz| (-1..=1).any(|dx| inside.contains(&(x + dx, z + dz))))
            };
            let new = surfaces(&wet(fill(blocks, origin, QUADS, &|x, z| (*height, [x * scale, z * scale], covered(x, z)), style)?));
            let mut all: Vec<Surface> = surfaces(&before).iter()
                .filter_map(|old| old.only(&|x, z| !new.iter().any(|n| n.covers(x, z)))).collect();
            all.extend(new);
            joined(&all)
        }
        CellWater::River { samples, half_widths, style } => {
            let scale = style.scale();
            let old = surfaces(&before);
            // The rim of older water may cover half a quad: only a full one is left out.
            let full = |x: f32, z: f32| [(-0.5, -0.5), (0.5, -0.5), (-0.5, 0.5), (0.5, 0.5)].iter()
                .all(|(dx, dz)| old.iter().any(|a| a.covers(x + dx, z + dz)));
            let surface = |x: f32, z: f32| {
                let Some((run, side, level, i, t)) = nearest(samples, x, z) else { return (0.0, [0.0; 2], false) };
                let half = |i: usize| half_widths.get(i).or(half_widths.last()).copied().unwrap_or(0.0);
                let half = half(i) + (half(i + 1) - half(i)) * t;
                // The textures scroll towards smaller u, which is downstream.
                (level, [-run * scale, side * scale], side.abs() <= half && !full(x, z))
            };
            // 2 m quads, so the band can follow bends.
            let new = surfaces(&wet(fill(blocks, origin, 16, &surface, style)?));
            // The halves that now lie under a new quad go.
            let mut all: Vec<Surface> = old.iter().filter_map(|a| a.pick(&|p| {
                let middle = (p.iter().map(|p| p[0]).sum::<f32>() / 3.0, p.iter().map(|p| p[1]).sum::<f32>() / 3.0);
                !p.iter().map(|p| (p[0], p[1])).chain([middle]).all(|(x, z)| new.iter().any(|n| n.covers(x, z)))
            })).collect();
            all.extend(new);
            joined(&all)
        }
        CellWater::Lay { surfaces: new, cut } => {
            let block = blocks[0].as_deref().ok_or("AREA: a cell without heights cannot hold water")?;
            let sample = |x: usize, z: usize| {
                let at = ((z + 1) * 19 + x + 1) * 2;
                f32::from(u16::from_le_bytes([block[at], block[at + 1]]) & super::HEIGHT_MASK) * 0.125 - 2048.0
            };
            let ground = |x: f32, z: f32| {
                let local = [(x - origin[0]) / 2.0, (z - origin[1]) / 2.0].map(|v| v.clamp(0.0, 16.0));
                let low = local.map(|v| (v as usize).min(15));
                let part = [local[0] - low[0] as f32, local[1] - low[1] as f32];
                let row = |dz: usize| sample(low[0], low[1] + dz) * (1.0 - part[0]) + sample(low[0] + 1, low[1] + dz) * part[0];
                row(0) * (1.0 - part[1]) + row(1) * part[1]
            };
            let new: Vec<Surface> = new.iter().filter_map(|s| {
                let mut s = s.clipped(origin)?;
                s.sink(&ground);
                Some(s)
            }).collect();
            let mut all: Vec<Surface> = surfaces(&before).iter().filter_map(|old| old.pick(&|p| {
                let (x, z) = (p.iter().map(|p| p[0]).sum::<f32>() / 3.0, p.iter().map(|p| p[1]).sum::<f32>() / 3.0);
                // At the rim old water only goes where new water covers all of it: the
                // two overlap a little rather than leave a gap.
                let within = |points: &Points| p.iter().all(|p| {
                    let (x, z) = point(p[0], p[1]);
                    (-1..=1).all(|dz| (-1..=1).all(|dx| points.contains(&(x + dx, z + dz))))
                });
                let covered = |x: f32, z: f32| new.iter().any(|n| n.covers(x, z));
                !cut.as_ref().is_some_and(|points| within(points)) && !(covered(x, z) && (cut.is_none() || p.iter().all(|p| covered(p[0], p[1]))))
            })).collect();
            all.extend(merged(new));
            joined(&all)
        }
        CellWater::Cut(points) => joined(&surfaces(&before).iter().filter_map(|old| old.only(&|x, z|
            !points.contains(&((x / 2.0).round() as i32, (z / 2.0).round() as i32)))).collect::<Vec<_>>()),
        CellWater::Surfaces { which, style } => joined(&surfaces(&before).into_iter().enumerate().filter_map(|(i, mut surface)| {
            if which.contains(&i) { surface.restyle(style.as_ref()?); }
            Some(surface)
        }).collect::<Vec<_>>()),
        CellWater::Steps(steps) => {
            let mut now = before;
            for step in steps { now = water_of(blocks, origin, step, now, &mut 0)?; }
            now
        }
    })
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
    let water = water_of(&blocks, origin, change, Vec::new(), dry)?;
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
        let river = BTreeMap::from([(17, CellWater::River { samples, half_widths: Arc::new(vec![6.0; 2]), style })]);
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
    fn a_moved_surface_is_cut_at_the_cell_borders() {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let (wet, _) = fill_cell(&area, 12.0);
        let lake = wet.cells[17].as_ref().unwrap().water_surfaces().remove(0);
        // From (32..64, 32..64) by 7 m each way and one metre up, over four cells.
        let moved = Arc::new(vec![lake.moved(&|p| [p[0] + 7.0, p[1] + 1.0, p[2] + 7.0], &|n| n, false)]);
        let changes = [17, 18, 33, 34].map(|i| (i, CellWater::Lay { surfaces: moved.clone(), cut: None }));
        let after = RawArea::from_bytes(area.with_water([0.0, 0.0], &BTreeMap::from(changes)).unwrap().0).unwrap();
        let mut whole = 0.0;
        for i in [17usize, 18, 33, 34] {
            let low = [(i % 16) as f32 * 32.0, (i / 16) as f32 * 32.0];
            for s in after.cells[i].as_ref().unwrap().water_surfaces() {
                let (a, b) = s.bounds();
                assert!((0..2).all(|k| a[k] >= low[k] - 0.01 && b[k] <= low[k] + 32.01), "{i} {a:?} {b:?}");
                for v in 0..(s.vertices.len() / VERTEX) as u32 { assert!((s.float(v, 4) - 13.0).abs() < 1e-3 && (s.float(v, 0x3c) - 3.0).abs() < 1e-3); }
                for t in s.indices.chunks_exact(3) {
                    let p = [t[0], t[1], t[2]].map(|i| s.position(i));
                    whole += ((p[1][0] - p[0][0]) * (p[2][1] - p[0][1]) - (p[1][1] - p[0][1]) * (p[2][0] - p[0][0])).abs() / 2.0;
                }
            }
        }
        assert!((whole - 32.0 * 32.0).abs() < 0.5, "{whole}");
        // Water with half a triangle missing at the rim does not open a gap: over cell 17
        // the old water goes only where all of it lies in the given ground.
        let inside: Points = (17..=30).flat_map(|z| (17..=30).map(move |x| (x, z))).collect();
        let cut = BTreeMap::from([(17, CellWater::Steps(vec![CellWater::Chunks(wet.cells[17].as_ref().unwrap().water_chunks()),
            CellWater::Lay { surfaces: Arc::new(Vec::new()), cut: Some(Arc::new(inside)) }]))]);
        let left = RawArea::from_bytes(wet.with_water([0.0, 0.0], &cut).unwrap().0).unwrap().cells[17].as_ref().unwrap().water_surfaces();
        assert!(left.iter().any(|s| s.height_at(33.0, 48.0).is_some()) && !left.iter().any(|s| s.height_at(48.0, 48.0).is_some()));
        // Laid where it was, it is the same water.
        let same = BTreeMap::from([(17, CellWater::Steps(vec![CellWater::Chunks(wet.cells[17].as_ref().unwrap().water_chunks()),
            CellWater::Lay { surfaces: Arc::new(vec![lake.clone()]), cut: None }]))]);
        let same = RawArea::from_bytes(wet.with_water([0.0, 0.0], &same).unwrap().0).unwrap();
        let mut now = same.cells[17].as_ref().unwrap().water_surfaces();
        assert_eq!(now.len(), 1);
        assert!((lake.height_at(41.3, 50.2).unwrap() - 12.0).abs() < 1e-3 && lake.height_at(20.0, 50.0).is_none());
        let sorted = |s: &Surface| { let mut t = s.triangles(); t.sort_unstable(); t };
        assert_eq!(sorted(&now.remove(0)), sorted(&lake));
    }

    #[test]
    fn a_river_ends_at_the_lake_and_both_can_be_cut() {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let style = |n: usize| WaterStyle::presets()[n].1;
        let bodies = |change: CellWater| {
            let bytes = area.with_water([0.0, 0.0], &BTreeMap::from([(0, change)])).unwrap().0;
            RawArea::from_bytes(bytes).unwrap().cells[0].as_ref().unwrap().water_bodies()
        };
        // The lake covers x 16..32 of cell 0, the river comes from the west.
        let inside: Points = (0..=16).flat_map(|z| (9..=16).map(move |x| (x, z))).collect();
        let lake = CellWater::Area { inside: Arc::new(inside), height: 11.0, style: style(1) };
        let river = CellWater::River { samples: Arc::new(vec![[0.0, 12.0, 16.0], [28.0, 11.0, 16.0]]),
            half_widths: Arc::new(vec![2.0, 6.0]), style: style(2) };
        let size = |b: &super::super::WaterBody| b.indices.chunks_exact(3).map(|t| {
            let p = [t[0], t[1], t[2]].map(|i| b.vertices[i as usize].position);
            ((p[1][0] - p[0][0]) * (p[2][2] - p[0][2]) - (p[1][2] - p[0][2]) * (p[2][0] - p[0][0])).abs() / 2.0
        }).sum::<f32>();
        let alone = bodies(CellWater::Steps(vec![CellWater::Chunks(Vec::new()), lake.clone()]));
        assert_eq!((alone.len(), size(&alone[0])), (1, 16.0 * 32.0));
        let both = bodies(CellWater::Steps(vec![lake.clone(), river.clone()]));
        assert_eq!(both.len(), 2);
        assert!(both[1].vertices.iter().all(|v| v.position[0] <= 16.0), "the river stops at the lake");
        let edge = |b: &super::super::WaterBody| b.vertices.iter().filter(|v| v.position[0] == 16.0).count();
        assert!(edge(&both[1]) >= 5, "without a gap: {}", edge(&both[1]));
        // Wider downstream.
        let reach = |from: f32, to: f32| both[1].vertices.iter().filter(|v| (from..=to).contains(&v.position[0]))
            .map(|v| (v.position[2] - 16.0).abs()).fold(0.0, f32::max);
        assert!(reach(12.0, 16.0) > reach(0.0, 4.0));
        // Water cut off along a line has a rim of half quads; a river that goes on there closes them.
        let long = |from: f32, to: f32| CellWater::River { samples: Arc::new(vec![[from, 11.0, 16.0], [to, 11.0, 16.0]]),
            half_widths: Arc::new(vec![6.0; 2]), style: style(2) };
        let west: Points = (-1..=8).flat_map(|x| (-1..=17).map(move |z| (x, z))).collect();
        let closed = area.with_water([0.0, 0.0], &BTreeMap::from([(0, CellWater::Steps(vec![long(0.0, 32.0),
            CellWater::Cut(Arc::new(west)), long(0.0, 28.0)]))])).unwrap().0;
        let closed = RawArea::from_bytes(closed).unwrap().cells[0].as_ref().unwrap().water_surfaces();
        for i in 0..120 { for z in [12.3, 14.9, 16.4, 19.7] {
            let x = 0.6 + i as f32 * 0.25;
            assert!(closed.iter().any(|s| s.height_at(x, z).is_some()), "a gap at {x}, {z}");
        } }
        // A lake laid over a river takes its place.
        let over = bodies(CellWater::Steps(vec![river, lake.clone()]));
        assert!(over[0].vertices.iter().all(|v| v.position[0] <= 16.0) && size(&over[1]) == 16.0 * 32.0);
        let half: Points = (0..=16).flat_map(|z| (12..=16).map(move |x| (x, z))).collect();
        let cut = bodies(CellWater::Steps(vec![lake.clone(), CellWater::Cut(Arc::new(half))]));
        assert!(size(&cut[0]) < 16.0 * 32.0 * 0.6 && cut[0].vertices.iter().all(|v| v.raw.len() == 72));
        let tar = bodies(CellWater::Steps(vec![lake.clone(), CellWater::Surfaces { which: vec![0], style: Some(style(5)) }]));
        assert_eq!((tar[0].header[0], tar[0].vertices.len()), (4, alone[0].vertices.len()));
        assert!(bodies(CellWater::Steps(vec![lake, CellWater::Surfaces { which: vec![0], style: None }])).is_empty());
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
