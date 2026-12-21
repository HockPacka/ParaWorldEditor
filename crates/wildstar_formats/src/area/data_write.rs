//! Per sample terrain data: holes (bit 15 of the heights) and the selector
//! byte of block 16 (road, zone slot, clutter suppression) with the zone ids of
//! block 28.
//!
//! Changes are absolute values for single samples, so applying them twice or
//! on top of other edits gives the same result.
use std::collections::BTreeMap;

use super::{BLOCK_SIZES, HEIGHT_MASK, RawArea};

/// Height vertices per tile side.
pub const VERTICES: usize = 257;
/// Selector texels per tile side, 0.5 m each.
pub const TEXELS: usize = 1024;
/// Selector bits: RoadMarch, the zone slot and clutter suppression.
pub const ROAD: u8 = 0x01;
pub const ZONE_SLOT: u8 = 0x18;
pub const NO_CLUTTER: u8 = 0x20;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TerrainData {
    /// Vertex `z * 257 + x` to "is a hole".
    pub holes: BTreeMap<usize, bool>,
    /// Texel `z * 1024 + x` to (bits this edit owns, their value).
    pub texels: BTreeMap<usize, (u8, u8)>,
    /// Cell index to its four zone ids.
    pub zones: BTreeMap<usize, [u32; 4]>,
}

impl TerrainData {
    pub fn is_empty(&self) -> bool {
        self.holes.is_empty() && self.texels.is_empty() && self.zones.is_empty()
    }
}

impl RawArea {
    /// The file with `data` applied; everything else stays byte for byte.
    pub fn with_terrain_data(&self, data: &TerrainData) -> Result<Vec<u8>, String> {
        if data.is_empty() {
            return Ok(self.original.clone());
        }
        if self.compressed {
            return Err("Terrain data of _Low tiles cannot be edited".into());
        }
        let mut output = self.original.get(..8).ok_or("AREA: no file header")?.to_vec();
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
                let cell = data_cell(cell, index, data)?;
                let len = u32::try_from(cell.len()).ok().filter(|&n| n <= 0x00ff_ffff)
                    .ok_or("AREA: cell too large")?;
                rebuilt.extend_from_slice(&((delta << 24) | len).to_le_bytes());
                rebuilt.extend_from_slice(&cell);
            }
            output.extend_from_slice(&(rebuilt.len() as u32).to_le_bytes());
            output.extend_from_slice(&rebuilt);
        }
        Ok(output)
    }
}

fn data_cell(cell: &[u8], index: usize, data: &TerrainData) -> Result<Vec<u8>, String> {
    let head = cell.get(..4).ok_or("AREA: cell without flags")?;
    let mut flags = u32::from_le_bytes(head.try_into().unwrap());
    let mut blocks: [Option<Vec<u8>>; 32] = std::array::from_fn(|_| None);
    let mut pos = 4;
    for (bit, size) in BLOCK_SIZES.iter().enumerate() {
        if flags & (1 << bit) != 0 {
            blocks[bit] = Some(cell.get(pos..pos + size).ok_or("AREA: block truncated")?.to_vec());
            pos += size;
        }
    }
    let tail = &cell[pos..];
    let (cx, cz) = (index % 16, index / 16);

    if !data.holes.is_empty() && let Some(heights) = blocks[0].as_mut() {
        // 19 x 19 samples with one vertex before the cell and one after it.
        for z in 0..19 {
            for x in 0..19 {
                let (Some(gx), Some(gz)) = ((cx * 16 + x).checked_sub(1), (cz * 16 + z).checked_sub(1))
                    else { continue };
                if gx >= VERTICES || gz >= VERTICES { continue; }
                let Some(&hole) = data.holes.get(&(gz * VERTICES + gx)) else { continue };
                let at = (z * 19 + x) * 2;
                let raw = u16::from_le_bytes([heights[at], heights[at + 1]]) & HEIGHT_MASK;
                let raw = if hole { raw | !HEIGHT_MASK } else { raw };
                heights[at..at + 2].copy_from_slice(&raw.to_le_bytes());
            }
        }
    }

    let mut texels = Vec::new();
    if !data.texels.is_empty() {
        for z in 0..64 {
            let row = (cz * 64 + z) * TEXELS + cx * 64;
            texels.extend(data.texels.range(row..row + 64).map(|(k, &v)| (z * 64 + k - row, v)));
        }
    }
    if !texels.is_empty() {
        let selector = blocks[16].get_or_insert_with(|| vec![0; BLOCK_SIZES[16]]);
        flags |= 1 << 16;
        for (at, (mask, value)) in texels {
            selector[at] = selector[at] & !mask | value & mask;
        }
    }
    if let Some(ids) = data.zones.get(&index) {
        blocks[28] = Some(ids.iter().flat_map(|v| v.to_le_bytes()).collect());
        flags |= 1 << 28;
    }

    let mut out = flags.to_le_bytes().to_vec();
    blocks.iter().flatten().for_each(|b| out.extend_from_slice(b));
    out.extend_from_slice(tail);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::area::builder::AreaBuilder;

    #[test]
    fn holes_and_selector_bits_reach_every_stored_copy_and_can_be_cleared() {
        let area = RawArea::from_bytes(AreaBuilder::flat(10.0, 0).build().unwrap()).unwrap();
        let mut data = TerrainData::default();
        // Vertex (16, 3) is shared by cells 0 and 1.
        data.holes.insert(3 * VERTICES + 16, true);
        data.texels.insert(5 * TEXELS + 70, (NO_CLUTTER, NO_CLUTTER));
        data.zones.insert(1, [7, 8, 0, 0]);
        let cut = RawArea::from_bytes(area.with_terrain_data(&data).unwrap()).unwrap();
        let cell = |a: &RawArea, i: usize| a.cells[i].clone().unwrap();
        assert!(cell(&cut, 0).hole_vertex(16, 3));
        assert!(cell(&cut, 1).hole_vertex(0, 3));
        assert!(!cell(&cut, 1).hole_vertex(1, 3));
        assert_eq!(cell(&cut, 0).height(16, 3), cell(&area, 0).height(16, 3));
        assert_eq!(cell(&cut, 1).zone_flag(6, 5).map(|f| f & NO_CLUTTER), Some(NO_CLUTTER));
        assert_eq!(cell(&cut, 1).zones(), Some([7, 8, 0, 0]));
        assert_eq!(cut.with_terrain_data(&data).unwrap(), cut.original);

        data.holes.insert(3 * VERTICES + 16, false);
        let filled = RawArea::from_bytes(cut.with_terrain_data(&data).unwrap()).unwrap();
        assert!(!cell(&filled, 0).hole_vertex(16, 3));
        assert!(!cell(&filled, 1).hole_vertex(0, 3));
    }
}
